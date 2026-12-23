---
source: mycelium-wasm-host/examples/first_stem_fleet.rs
scene: docs/examples/scenes/first-stem-fleet.scene.jsonl
recorded_from: mycelium-wasm-host/examples/first_stem_fleet.rs
chapter: 1
spine: 1
themes: [developer, operations, security]
capabilities: [GC3, GC7]
patterns: [P12, P13]
ci: "✓"
---

# A stem fleet grows the capability it lacks, and re-heals it

## In brief

The Riverside Seed Library runs a few spare machines and wants one small service always answering, without
anyone choosing which machine runs it. Here the service is a stand-in, `demo/echo`, and the machines are three
generic hosts, called stems, that share one unit file: it asks for exactly two providers of `demo/echo` and trusts
one publisher for it. No stem is told what to run. Each stem sees the fleet below its floor, elects itself,
installs the signed component from the catalogue and advertises it; when one stops, the spare one does the same.

In this example you will:

- publish one signed catalogue entry and declare a floor of two providers for it;
- watch stems elect themselves and install the entry from a trusted, namespace-bound publisher;
- call the capability by discovery, not by address;
- stop a provider and see the standby restore the floor, with no operator acting.

<div class="flow-player" id="fleet-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/first-stem-fleet.scene.jsonl"
     data-flow-trace="examples/traces/first-stem-fleet.jsonl"
     data-flow-lead="recorded"
     data-flow-label="Three stems grow demo/echo and re-heal it"
     data-flow-record="cargo run -p mycelium-wasm-host --example first_stem_fleet -- --record docs/examples/traces/first-stem-fleet.jsonl">
<p>On the documentation site, an animated diagram plays here: a recorded run of this example when the build has
one, and the authored illustration of the pattern otherwise. The diagram below shows the same six steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A stem fleet grows the capability it lacks, and re-heals it
  accDescr: The seed's librarian publishes a signed demo/echo entry to the catalogue. Three stems share one unit file that asks for two providers. Two stems elect themselves, install the signed entry and advertise it; the seed resolves two providers and calls one. One stem stops, the fleet is below its floor, and the standby stem installs the same entry, so the seed resolves two providers again.
  CAT[("signed catalogue")] -->|"① publish installable/demo/echo"| STEMS
  subgraph STEMS["stems ×3 · one unit file · floor 2"]
    S0((stem-0))
    S1((stem-1))
    S2((stem-2))
  end
  S0 -.->|"② self-elect"| S0
  CAT -->|"③ signed install"| S1
  S0 -->|"④ advertise cap/…/demo/echo"| SEED((seed · caller))
  SEED -->|"④ call hello stem"| S0
  S0 -.->|"⑤ stops"| X[gone]
  CAT -->|"⑥ re-heal: install on the standby"| S2
  S2 -->|"⑥ advertise"| SEED
```

## Run it

You need the repository's Rust toolchain and permission to bind loopback sockets. From the repository root:

```bash
cargo run -p mycelium-wasm-host --example first_stem_fleet
```

To record the run for the diagram at the top of this page, and to build and serve the site:

```bash
cargo run -p mycelium-wasm-host --example first_stem_fleet -- --record docs/examples/traces/first-stem-fleet.jsonl
pip install -r docs/requirements-docs.txt
mkdocs serve
```

The [trace format](traces/FORMAT.md) (version 2) describes what the recorder writes.

**You should see**, after the declaration it prints (the node addresses vary from run to run):

```text
PASS: two generic hosts installed demo/echo; one remains available
PASS: discovered provider echoed hello stem
PASS: observed providers map to units that declare WASM hosting
PASS: remaining hosts restored the declared floor after graceful removal
```

With `--record`, one more line follows: `PASS: recorded the run to …`, with the number of events and decisions.

## What this run shows, and what it does not

**What it asserts.** The run exits non-zero unless the seed resolves exactly two `demo/echo` providers and
exactly two stems host it; those two agree for a full declare-and-tick cycle; a provider found by discovery
echoes `hello stem`; `wire-check` says the three declarations can host the floor, and each observed provider maps
to a unit that declares WASM hosting; and, after one hosting stem stops, the seed again resolves two providers,
none of them the stopped one, and both remaining stems host. With `--record`, the recorder also checks that the
six walkthrough steps were seen in order, that the seed resolved two providers before the stop, and that a stem
other than the stopped one completed an install after it; it exits non-zero otherwise, and leaves no trace. The
example's tests feed those checks runs that go wrong, so each is shown to fail. Recording only reads: each stem's
decisions go to a sink the recorder taps, and a decision sink never changes a decision, so `--record` runs the
same fleet as the plain command. What it prints beyond those lines (the declaration, the export path) is not
checked.

**What is a stand-in.** Everything runs in one process on loopback: four nodes (the seed and three stems) share
one runtime, so no message crosses a machine boundary. The component is a checked-in echo fixture, signed with a
key made from fixed bytes that the example prints as a demo key. Self-election is set to always elect
(`self_elect_p = 1.0`), so all three stems may install at first and the third withdraws above the ceiling
(`prov.shed`); the authored illustration shows the two-stem path and a recording shows what this run did.

**What was in force.** The default development settings: no TLS, no CA admission, no audit trail, no
authentication on the call. The unit file binds the publisher to `demo/echo`
(`[hosts].publisher_namespaces`), so the install is refused for any other namespace. The stop is graceful
(`Stem::stop`, then `shutdown`), not a crash.

**What it does not exercise.**

- **Limitation:** a crash, a partition or a restart. The provider stops cleanly; nothing is killed, cut off or
  restarted from disk, so recovery after a crash is not shown here
  ([what is proven: the teaching checks](https://github.com/RichardTathata/mycelium/blob/main/docs/operations/what-is-proven.md#developer-teaching-checks-added-2026-10-02)).
- **Limitation:** more than one machine, and scale. Four nodes on one host; multi-machine recovery and a fleet at
  scale are separate claims
  ([what is proven: the nightly scale runner](https://github.com/RichardTathata/mycelium/blob/main/docs/operations/what-is-proven.md#v1-nightly-scale-runner)).
- **Limitation:** a deployment. No named third-party deployment runs this
  ([what is proven: deployments](https://github.com/RichardTathata/mycelium/blob/main/docs/operations/what-is-proven.md#named-third-party-production-deployment)).
- **Limitation:** the floor is a target the fleet converges to, not a count it guarantees at every instant; the
  example waits for it, and a recording may show the band at three, or the gap after the stop not at all.

## Walkthrough

### ① The library publishes a signed entry {#step-1}

<a class="flow-step" href="#fleet-flow" data-flow-step="1">▶ Show this step</a>

The seed runs a librarian over a local library: one artifact, the echo component, listed in a manifest entry
signed by the publisher key. The librarian publishes the entry into the gossip KV, where every stem reads it as
`installable/demo/echo/{artifact-hex}`.

```rust title="mycelium-wasm-host/examples/first_stem_fleet.rs"
--8<-- "mycelium-wasm-host/examples/first_stem_fleet.rs:library"
```

The unit file every stem starts with trusts that publisher, binds it to `demo/echo`, and asks for a floor and a
ceiling of two:

```rust title="mycelium-wasm-host/examples/first_stem_fleet.rs"
--8<-- "mycelium-wasm-host/examples/first_stem_fleet.rs:declare"
```

1. `[[presence]]` is the band: `min_providers` is the floor, `max_providers` the ceiling.
2. `publisher_namespaces` limits what the trusted key may provide; an entry it signs for another name is refused.
3. `[[requirement]]` says the fleet itself wants `demo/echo`. Each provisioning round runs two passes: the demand
   pass answers a requirement no live provider meets (`prov.demand_response`), and the floor pass keeps the band's
   floor (`prov.presence_floor`). Declaring both is what makes step 3 start on demand and step 6 on the floor.

### ② Stems see the gap and elect themselves {#step-2}

<a class="flow-step" href="#fleet-flow" data-flow-step="2">▶ Show this step</a>

Each stem runs a provisioning round on its own tick. With no provider live, the requirement is unmet and the fleet
is below its floor, so the round asks `prov.self_election`; here it always elects. The chevron marks a stem that
took the job.

```rust title="mycelium-wasm-host/examples/first_stem_fleet.rs"
--8<-- "mycelium-wasm-host/examples/first_stem_fleet.rs:stems"
```

1. The three stems are identical: the same unit file and the same options. Nothing assigns one of them.
2. With `--record`, each stem gets a decision sink (`StemOptions::trace`); the recorder only reads it.

### ③ A signed install {#step-3}

<a class="flow-step" href="#fleet-flow" data-flow-step="3">▶ Show this step</a>

The elected stem resolves the catalogue entry, checks that a trusted publisher bound to `demo/echo` signed it,
and starts installing it. No provider is live, so the requirement is unmet, and the demand pass, which runs
before the floor pass in each round, starts the install (`prov.demand_response`, reason `unmet_demand_live`).
The chip is dashed while the install runs and the component's probe has not yet passed.

### ④ Serve: advertise, discover, call {#step-4}

<a class="flow-step" href="#fleet-flow" data-flow-step="4">▶ Show this step</a>

When the install completes (`prov.install`, `completed`), the stem advertises `cap/{node_id}/demo/echo`. The
seed never learns an address: it resolves `demo/echo` and waits until it sees two providers.

```rust title="mycelium-wasm-host/examples/first_stem_fleet.rs"
--8<-- "mycelium-wasm-host/examples/first_stem_fleet.rs:floor"
```

Then it calls one of the providers it discovered:

```rust title="mycelium-wasm-host/examples/first_stem_fleet.rs"
--8<-- "mycelium-wasm-host/examples/first_stem_fleet.rs:call"
```

1. `cap_invoke_kind("demo", "echo")` names the capability, not the node.
2. The reply is the component's own output, checked byte for byte.

### ⑤ A provider stops {#step-5}

<a class="flow-step" href="#fleet-flow" data-flow-step="5">▶ Show this step</a>

The example stops one hosting stem and shuts its node down. Its advertisement leaves the seed's view, and the
fleet is below its floor again.

```rust title="mycelium-wasm-host/examples/first_stem_fleet.rs"
--8<-- "mycelium-wasm-host/examples/first_stem_fleet.rs:stop"
```

### ⑥ The fleet re-heals {#step-6}

<a class="flow-step" href="#fleet-flow" data-flow-step="6">▶ Show this step</a>

The standby stem's next round sees one provider against a floor of two. The requirement is met (one provider is
live), so this time the floor pass starts the install (`prov.presence_floor`, reason `below_floor`): the standby
elects itself and installs the same signed entry, and the seed resolves two providers again. The example only
waits for it.

```rust title="mycelium-wasm-host/examples/first_stem_fleet.rs"
--8<-- "mycelium-wasm-host/examples/first_stem_fleet.rs:reheal"
```

1. Recovery may finish between two looks, so the example does not require seeing the gap.

## What to try next

- Change `publisher_namespaces` to `["demo/other"]`. No stem installs `demo/echo`: the key is trusted but not
  bound to that name, so each round refuses it (`prov.presence_floor`, reason `namespace_not_bound`) and the
  example's first wait fails.
- Set `self_elect_p` to `0.3`. Fewer stems elect in each round, so the band overshoots less often and the floor
  fills over more rounds.

## Where this matters

- [Developer](../themes/developer.md): asking for a capability by name and letting the fleet provide it.
- [Operations](../themes/operations.md): presence bands, and recovery from a lost provider with no operator.
- [Security](../themes/security.md): installing only what a trusted publisher signed, for the names it is bound to.
- Next in chapter 1: the tutorial's [code to declarations](https://github.com/RichardTathata/mycelium/blob/main/docs/guide/tutorials/02-code-to-declarations.md).

## Tested by

- The CI job **wasm-host** runs the recorder's tests (`cargo test -p mycelium-wasm-host --examples`), then this
  example on every change, with `--record`, and then `scripts/check-stem-observations.py` against its export (✓).
- The `docs-prototype` workflow records the diagram at the top of this page from this example, checks the trace
  names the commit built, runs the renderer's seek test over the recording and the authored scene, and checks the
  scene's names against the library code.
