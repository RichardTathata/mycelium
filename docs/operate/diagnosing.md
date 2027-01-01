---
theme: operate
---

# Find out why something is wrong or missing

```mermaid
flowchart TB
  accTitle: Three questions to any node that is up
  accDescr: First ask a node what is wrong and read how much of the fleet it hears. If it hears only a part, ask another node. Then look at what it sees, and at what happened before. With that, act.
  D["diagnose: what is wrong, and what to do"] --> C{"does this node<br/>hear the whole fleet?"}
  C -->|"no"| O["ask another node"] --> D
  C -->|"yes"| F["fleet: what it sees"]
  F --> E["explain: what happened before"]
  E --> ACT["act"]
```

## What it is

There is no central place that knows whether the fleet is well. Instead every node looks at its own copy of the shared
state and can tell you what seems wrong, in words. You can ask any node that is up.

## Why it matters

At six in the morning in Riverside, the kitchen's orders stop. The person on call did not build the system. They need one
address to ask, and an answer that says what is wrong, where, and what to do.

## When to use it, and when not

- **Use it** when something is missing, slow or refused.
- **Before a node starts,** ask [`mycelium doctor`](get-and-start-a-node.md#ask-before-you-start) instead.
- **Before the fleet carries anything,** run `mycelium test --faults <units>`. It builds a small fleet from your unit files,
  breaks it in several ways, and says what held ([fault classes](../features/test-faults.md)).

## How

### Ask a node

| Question | Address | In your program |
|---|---|---|
| What is wrong, and what should I do? | `GET /gateway/diagnose` | `agent.fleet_diagnosis()` |
| What do you see? | `GET /gateway/fleet` | `agent.fleet_snapshot()` |
| What happened before? | `GET /gateway/explain?since=<ms>` | |
| What do you enforce, and what not? | `GET /gateway/guarantees` | `agent.guarantee_report()` |

All four need the right `fleet:read`. In this example one depot asks for too few helpers, and another depot, which was told
nothing, finds the fault:

<!-- snippet: examples/coop/src/bin/diagnostics.rs#diagnose -->
```rust title="examples/coop/src/bin/diagnostics.rs"
let diagnosis = b.agent.fleet_diagnosis();
println!("\n┌─ fleet diagnosis (observer: {}) ─────────────────────────", diagnosis.observer);
println!("│ {}", diagnosis.summary);
for f in &diagnosis.findings {
    println!("│ • [{:?}] {}", f.severity, f.cause);
}
if let Some(caveat) = &diagnosis.caveat {
    println!("│ {caveat}");
}
```

Turn on [`emergent_detectors_enabled`](../reference/configuration.md#emergent_detectors_enabled) in production. Without it
the first two questions still work, but the node does not notice things that go back and forth, and has no history for
`explain`.

### Read the caveat first

The answer is what one node believes. If it hears only a part of the fleet, or is overloaded itself, it usually says
so in `caveat`. A node that has been cut off for a while may have forgotten the others and give no caveat at all. So always ask a
second node. When the fleet is settled, all nodes with the same settings give the same findings. If they do not, one of them is
cut off or overloaded.

### A service is not found

1. Ask `/gateway/fleet` on the node that looks for it: `capability_coverage_gaps` lists needs without a provider.
2. Is the provider up, and does its own `/stats` show peers? If it is alone, mend the [connection](membership-and-topology.md).
3. Is the offer there with another schema or other values than the filter asks for? `mycelium wire-check` compares them
   before you start ([wire-check](../features/unit-files-and-wire-check.md)).
4. Should a stem install it? It does so only if its file allows the kind, trusts the publisher and
   [names what that publisher may provide](../reference/unit-file.md#hosts), and if it has room. Start the stem with
   `--trace-dir <dir>`; after you stop it in order, `mycelium explain <dir>/decisions.jsonl` says for each round why it did or did not
   install.

### A service is found, and calls fail

- The offer is made through the gateway, and the program behind it has crashed. The node keeps renewing the offer. Restart
  that node, or withdraw the offer with `DELETE /gateway/capability/{handle_id}`. To prevent it, make such offers
  [with a lease](../develop/service-calls.md#offer-and-serve).
- `individual_frames_dropped` in `/stats` rises on one of the two nodes. It says at which point calls are lost
  ([each reason](../operations/metrics.md#reading-stats)).
- `individual_flood_fallbacks` rises: the two nodes have no direct connection. Keep one open with
  `agent.connect_peer(peer)` ([two nodes that call each other all the time](../features/service-calls.md#two-nodes-that-call-each-other-all-the-time)).

### A group has the wrong size

`governed_group_conflict`: the group has more or fewer members than you asked for. Often an old wish is still valid. Publish
the one you mean.

`governed_group_thrash`: the number also jumps up and down, because something makes nodes join while the wish makes them
leave. Stop the one or the other. In `governed_groups`, `flaps` shows which group it is.

### Many nodes are too busy

`opacity_storm`: more than a third of the nodes say that they are overloaded, so the rest gets all the work. Add nodes, or
send less. The finding names who sends most. `opacity_oscillation`: nodes change between busy and free all the time, since
the load is right at the limit. Smooth the load.

### One node does everything

`role_concentration`: queues, boards and wikis each have one node that does their writing, and one node has most of these
jobs. Nothing is broken, and that is why
you would not notice until this node goes down. Let other nodes run these parts too. In a fleet of three nodes a high number
is ordinary. 0 from a node that hears few others means that it cannot say.

### An agreement does not come about

`mycelium_consensus_timeouts_total` counts attempts that ended without a decision, and says why:

| `reason` | What it means | What to do |
|---|---|---|
| `no_voters` | nobody answered | mend the connection; see that every member listens |
| `promise_short`, `quorum_short` | some answered, but not enough | bring members back, or relieve them; see that `quorum_size` is not set too high |
| `all_opaque` | every member is overloaded | relieve them |
| `contended` | somebody else was faster | nothing; try again. If it goes on, let fewer nodes propose the same thing |
| `unrecorded` | this node could not write its vote to disk | look at the disk |
| `blocked` | a member knows that something was accepted, and not what | try again; bring back the members that took part |
| `empty_groups` | no group was named | mend the call |
| `ballot_exhausted` | the counter of this question stands at its end, which does not happen by itself | look for a member that wrote a false record |

A refusal is not a fault of the network. The error names it, and
[the list of refusals](../features/consensus-electorates.md#refused-electorate_unavailable) says what to do about each.

<a id="consensus-refused--topology_unsatisfied"></a>`topology_unsatisfied`: enough members voted, but not from enough places.
Bring back nodes in the missing places. If you cannot wait, an operator may lift the rule for this group with
`POST /gateway/govern/topology-override`, and must set it back later, since it does not end by itself
([more](../features/consensus-electorates.md#refused-topology_unsatisfied)).

### A lock does not come free

`GET /consensus/lock/<name>` on any gateway shows whether the lock is held, and `lease_expired` whether its time is up. The lock
of a node that died ends by itself after the lease. Wait for that, and do not try to break it: another holder would then work at
the same time as the first. If it is renewed again and again, its holder is alive.

### Two answers were decided

`commit_conflict`, or `consensus_split_decisions` above 0: two values were decided for one question. Usually the members of a
group changed during the vote, or a cut network came together again. Ask every node, since only one that saw both can count
it. Check that the work itself [refuses an old number](../develop/agreeing.md#protect-the-thing-itself). Do not shut out a
node because of this number alone: it does not say who was wrong
([how to read it](../features/consensus-electorates.md#two-live-decisions-for-one-slot)).

### Schema mismatch

`schema_mismatch` rises: a node got data in a version that it cannot turn into the one it wants, and left that provider out.
Publish [the missing step](../develop/logs-and-schemas.md#read-an-older-version), or bring the older program up to date.

### Follow one request through several nodes

Give the request an id (`correlation`). Every node writes it into its records. Collect the files and read them as one story:

```sh
mycelium explain --correlation <id> north/evidence.log south/evidence.log
```

[Causal records](../features/causal-records.md) says how to set the id, and how to find all that came out of one decision.

### Keep a failure for later

Some faults depend on timing and do not come back when you look. A special build of the node can record a run so that it can
be played again ([record a run](../features/replay.md#capture-a-run-of-a-node-and-read-it)). Before you give such a recording
to anybody, check it for secrets.

## Limitations

- **Limitation:** each answer is the view of one node. One that is cut off cannot tell a crashed node from one it does not
  reach ([the caveat](#read-the-caveat-first)).
- **Limitation:** the history for `explain` is short, in memory, and gone after a restart
  ([`emergent_detectors_enabled`](../reference/configuration.md#emergent_detectors_enabled)).
- **Limitation:** the finished programs cannot record a run for replay. It takes a build of your own
  ([replay](../features/replay.md#turn-it-on)).

## Examples that show this

- [Look after a fleet with what it says about itself](../examples/operators-morning.md): one node did nothing, and says why.
- [`diagnostics`](../../examples/README.md#the-capability-matrix): the example above. Run
  `cargo run -p mycelium-coop-examples --bin diagnostics`.

## Reference

- [Alerts for Prometheus](../operations/metrics.md#prometheus-alert-recipes), ready to copy.
- [Reading `/stats`](../operations/metrics.md#reading-stats), and [every metric](../operations/metrics.md).
- [The rule catalogue](../reference/rule-catalogue.md): each decision a node takes, and its possible reasons.
- [Doctor](../features/doctor.md), [fault classes](../features/test-faults.md), [replay](../features/replay.md).
