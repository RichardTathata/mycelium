---
source: mycelium-blackboard/examples/microgrid.rs
recorded_from: mycelium-blackboard/examples/microgrid_viz.rs
themes: [developer, operations, security, audit]
features: [blackboard]
ci: "✓"
---

# A microgrid shares its surplus with no dispatcher

<div class="flow-player" id="microgrid-flow"
     data-flow-trace="examples/traces/microgrid.jsonl"
     data-flow-renderer="microgrid"
     data-flow-label="A recorded run of the community microgrid"
     data-flow-record="cargo run -p mycelium-blackboard --example microgrid_viz -- --record docs/examples/traces/microgrid.jsonl --ticks 120">
<p>On the documentation site, a recorded run of this example plays here. The diagram below shows the same flow.</p>
</div>

<p class="flow-honesty">The animation is a recorded illustration of one run of the example's agents, not the runtime replay validation described in <code>docs/wiki/dev/testing/replay.md</code>.</p>

```mermaid
flowchart LR
  accTitle: A community microgrid on one blackboard
  accDescr: An inverter posts surplus energy facts to one shared pool on feeder 4. A forecaster and a tariff agent read the whole pool without removing anything. A community battery and an EV charger claim facts competitively, so each fact goes to exactly one of them, which acks it once. When the inverter stops, the pool drains with every fact consumed exactly once.
  INV["☀ inverter"] -->|"① post surplus"| POOL[("feeder 4 · shared fact pool")]
  POOL -.->|"② rd: read, remove nothing"| F[forecaster]
  POOL -.->|"② rd"| T[tariff]
  POOL -->|"③ claim: one winner per fact"| B["🔋 community-battery"]
  POOL -->|"③ claim"| C["⚡ ev-charger"]
  B -->|"④ ack"| DONE(("⑤ each fact consumed once"))
  C -->|"④ ack"| DONE
```

## In brief

A neighbourhood energy co-op keeps one shared pool of facts about surplus solar power, and nobody hands
out the work. Anyone may read the whole pool as often as they like, and reading removes nothing. Using a
unit of surplus is different: the storage agents race to claim it, the board gives each unit to exactly
one of them, and an ack records that it was used. The pattern fits any finite resource that many parties
watch and few may take, such as donated food, spare charging slots or volunteer shifts.

In this example you will:

- post surplus facts to a blackboard that every agent shares;
- see two readers observe the same pool at once without changing it;
- see two executors compete for each fact, with one winner per fact;
- check that every fact was consumed exactly once.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`). From the repository root:

```bash
cargo run -p mycelium-blackboard --example microgrid
```

To watch it live in a browser, run the dashboard and open <http://127.0.0.1:8091/>:

```bash
cargo run -p mycelium-blackboard --example microgrid_viz --features gateway,metrics
```

The animation at the top of this page is a recording of that dashboard's agents. To make your own and see
it here, record a run, then build and serve the site:

```bash
cargo run -p mycelium-blackboard --example microgrid_viz -- --record docs/examples/traces/microgrid.jsonl --ticks 120
pip install -r docs/requirements-docs.txt
mkdocs serve
```

The recorder uses a fixed seed and simulated time, so the same command records the same snapshots.

From the first command you should see (the split between the two executors varies from run to run):

```text
inverter: posted 12 surplus facts on feeder 4
forecaster: sees 12 surplus facts (shared, non-destructive)
tariff agent: sees 12 surplus facts (same facts, concurrently)
executor ev-charger: charged from 5 surplus facts
executor community-battery: charged from 7 surplus facts
microgrid: all 12 surplus facts consumed exactly once (rd shared, in competitive)
```

## What this establishes — and its limits

**What the run shows.** On one board, reading is shared and removes nothing, and each surplus fact is
claimed by exactly one executor and consumed once. `microgrid.rs` asserts it: both readers see all twelve
facts, the executors consume twelve in total, and no id is claimed twice. The recorder asserts the same
for the animated run, and exits non-zero if it fails: every walkthrough step is reached, in order; a read
never changes the pool; no fact is claimed twice; and once the pool drains, consumed equals posted.

**What is simplified.** Everything runs in one process on one node: the inverter, the readers and the
executors are tasks sharing one board, so no message crosses a network. The board keeps its facts in
memory only (`persist` is off). Charging is a comment, and the energy values are made up. In the recording,
time is simulated in ticks and a fixed seed picks which executor asks first; the board still serialises
the two claims under its lock. Enforcement is off: claims use `claim`, not the claim door `claim_in`, so
no exposure rule or authority check runs; the node uses the default development settings, with no TLS, no
CA admission and no audit trail.

**What it does not establish.** Durability (nothing is written to disk, so a restart loses the pool);
behaviour under failure or partition (there is no second node, no secondary board, and no abandoned claim
is re-queued); scale (twelve facts here, under a hundred in the recording); and deployment (one process on
loopback).

## Walkthrough

### 1. The inverter posts surplus

<a class="flow-step" href="#microgrid-flow" data-flow-step="1">▶ show this step</a>

Each unit of surplus is a fact: a set of string attributes the board can match on, and an opaque payload.
Posting adds it to the pool that every agent on the board shares.

```rust title="mycelium-blackboard/examples/microgrid.rs"
--8<-- "mycelium-blackboard/examples/microgrid.rs:post"
```

1. The attributes are what a predicate matches: here `kind`, `feeder` and `kwh`.
2. `post` returns the fact's id, which later becomes the claim handle.

### 2. Two readers see the same pool

<a class="flow-step" href="#microgrid-flow" data-flow-step="2">▶ show this step</a>

The forecaster and the tariff agent both read every surplus fact. A read (`rd`) is non-destructive, so
both see all twelve, and the pool is unchanged afterwards.

```rust title="mycelium-blackboard/examples/microgrid.rs"
--8<-- "mycelium-blackboard/examples/microgrid.rs:read"
```

1. A `Predicate` selects facts by attribute; this one matches every surplus fact.
2. Readers do not coordinate with each other, and no reader can starve another.

### 3. Two executors claim, competitively

<a class="flow-step" href="#microgrid-flow" data-flow-step="3">▶ show this step</a>

The community battery and the EV charger each loop on `claim`. A claim (`in`) takes the oldest matching
fact out of the pool under one lock, so when both ask at once, each fact goes to exactly one of them and
the other gets the next fact, or none.

```rust title="mycelium-blackboard/examples/microgrid.rs"
--8<-- "mycelium-blackboard/examples/microgrid.rs:claim"
```

1. Both executors run the same loop on the same predicate; there is no dispatcher choosing between them.
2. A claimed fact leaves the readable pool at once: readers no longer see it.

### 4. The winner acks: consumed once

<a class="flow-step" href="#microgrid-flow" data-flow-step="4">▶ show this step</a>

The executor that won a fact uses it, then acks it. The ack is terminal: the board never hands that fact
out again, and a second ack of the same id is refused rather than counted twice.

```rust title="mycelium-blackboard/examples/microgrid.rs"
--8<-- "mycelium-blackboard/examples/microgrid.rs:ack"
```

1. The id the claim returned is the handle the ack names.
2. An executor that decides not to use a fact calls `release` instead, and the fact returns to the pool.

### 5. The pool drains, and the count checks out

<a class="flow-step" href="#microgrid-flow" data-flow-step="5">▶ show this step</a>

When a claim finds nothing three times in a row, the executor stops. The example then checks the
exactly-once property directly: every posted fact was consumed, and no id appears twice.

```rust title="mycelium-blackboard/examples/microgrid.rs"
--8<-- "mycelium-blackboard/examples/microgrid.rs:drain"
```

```rust title="mycelium-blackboard/examples/microgrid.rs"
--8<-- "mycelium-blackboard/examples/microgrid.rs:verify"
```

1. `total` sums what each executor reports; `ids` is every id either of them claimed.
2. The assertions fail the run, so the example exits non-zero if the property ever breaks.

## What to try next

- Add a third executor to the list in step 3. The facts spread across three winners, and the
  exactly-once check still holds.
- Raise `SURPLUS_FACTS` to a thousand. The two executors still consume each fact exactly once.
- Call `release` instead of `ack` for some facts. A released fact returns to the pool and is claimed
  again, so the check in step 5 fails on a repeated id: only an ack consumes a fact.

## Where this matters

- [Developer](../themes/developer.md): coordinating work through shared state, with no coordinator.
- [Operations](../themes/operations.md): the live dashboard and its Ops Console link, for watching a
  pool fill and drain.
- [Security](../themes/security.md): who may claim. A claim can go through the claim door
  (`claim_in`), which decides it under a configured exposure rule before the fact moves.
- [Audit](../themes/audit.md): the claim door's decision record, and the exactly-once check this
  example asserts.

## Tested by

- The CI job **Blackboard** runs `mycelium-blackboard/ci_smoke.sh`, which runs this example and checks
  its final line, on every change (✓).
- The `docs-prototype` workflow records the animation at the top of this page from `microgrid_viz`, and fails
  if a walkthrough step is missing from the run or a fact is consumed twice.
