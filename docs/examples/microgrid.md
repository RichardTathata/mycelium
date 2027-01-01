---
source: mycelium-blackboard/examples/microgrid.rs
recorded_from: mycelium-blackboard/examples/microgrid_viz.rs
chapter: 10
themes: [develop, operate, secure, audit]
features: [blackboard]
patterns: [P20]
ci: "✓"
---

# A microgrid shares its surplus with no dispatcher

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

<div class="flow-player" id="microgrid-flow"
     data-flow-trace="examples/traces/microgrid.jsonl"
     data-flow-renderer="microgrid"
     data-flow-label="A recorded run of the community microgrid"
     data-flow-record="cargo run -p mycelium-blackboard --example microgrid_viz -- --record docs/examples/traces/microgrid.jsonl --ticks 120">
<p>On the documentation site, a recorded run of this example plays here. The diagram below shows the same flow.</p>
</div>

<p class="flow-honesty">Recorded illustration of one run; not a replay. Playing it back shows what one run of the example's agents did; it re-runs nothing. Mycelium's replay of a recorded run is a separate check: <a href="../guide/19-replay-and-simulation.md">replay and simulation</a>.</p>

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
python3 scripts/build-docs-site.py --serve
```

The recorder uses a fixed seed and simulated time, so the same command records the same sequence of posts,
reads, claims and acks. The fact ids differ from run to run: the board makes them from the date of its term
and a counter, so the ids in the snapshots and in the step notes change. The [trace format](traces/FORMAT.md)
describes what it writes.

From the first command you should see (`…` stands for what varies from run to run: which executor ends first, and how they split the facts):

<!-- output: mycelium-blackboard/ci_smoke.sh::microgrid -->
```text
inverter: posted 12 surplus facts on feeder 4
forecaster: sees 12 surplus facts (shared, non-destructive)
tariff agent: sees 12 surplus facts (same facts, concurrently)
executor …: charged from … surplus facts
executor …: charged from … surplus facts
microgrid: all 12 surplus facts consumed exactly once (rd shared, in competitive)
```

## What this run shows, and what it does not

**What it asserts.** On one board, reading is shared and removes nothing, and each surplus fact is
claimed by exactly one executor and consumed once. `microgrid.rs` asserts it: both readers see all twelve
facts, the executors consume twelve in total, and no id is claimed twice. The recorder asserts the same
for the animated run, and leaves no trace and exits non-zero if any check fails: every walkthrough step
is reached, in order; both readers see the whole pool, and a claimed fact is no longer in it; no fact is
handed out twice, and only a held fact is acked; and at the end nothing is held and consumed equals posted.
The example's tests feed these checks runs that go wrong, so each check is shown to fail.

**What is a stand-in.** Everything runs in one process on one node: the inverter, the readers and the
executors are tasks sharing one board, so no message crosses a network. The board keeps its facts in
memory only (`persist` is off). Charging is a comment, and the energy values are made up. In the recording,
time is simulated in ticks and a fixed seed picks which executor asks first; the board still serialises
the two claims under its lock.

**What was in force.** Enforcement is off: claims use `claim`, not the claim door `claim_in`, so
no exposure rule or authority check runs; the node uses the default development settings, with no TLS, no
CA admission and no audit trail.

**What it does not exercise.**

- **Limitation:** durability. Nothing is written to disk, so a restart loses the pool. A persisted board
  is a separate claim ([what is proven: persisted state](../operations/what-is-proven.md#persisted-state-repaired-before-first-acknowledged)).
- **Limitation:** failure or partition. There is no second node and no secondary board, and no abandoned
  claim is re-queued; a promoted board's handling of acked facts is shown elsewhere
  ([what is proven: board failover](../operations/what-is-proven.md#board-failover-retires-acked)).
- **Limitation:** scale. Twelve facts here, under a hundred in the recording
  ([what is proven: the nightly scale runner](../operations/what-is-proven.md#v1-nightly-scale-runner)).
- **Limitation:** deployment. One process on loopback
  ([what is proven: deployments](../operations/what-is-proven.md#named-third-party-production-deployment)).

## Walkthrough

### 1. The inverter posts surplus

<a class="flow-step" id="step-1" href="#microgrid-flow" data-flow-step="1">▶ Show this step</a>

Each unit of surplus is a fact: a set of string attributes the board can match on, and an opaque payload.
Posting adds it to the pool that every agent on the board shares.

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

1. The attributes are what a predicate matches: here `kind`, `feeder` and `kwh`.
2. `post` returns the fact's id, which names the fact for as long as the board keeps it.

### 2. Two readers see the same pool

<a class="flow-step" id="step-2" href="#microgrid-flow" data-flow-step="2">▶ Show this step</a>

The forecaster and the tariff agent both read every surplus fact. A read (`rd`) is non-destructive, so
both see all twelve, and the pool is unchanged afterwards.

<!-- snippet: mycelium-blackboard/examples/microgrid.rs#read -->
```rust title="mycelium-blackboard/examples/microgrid.rs"
// ── Non-destructive readers (rd): forecaster + tariff agent both see the pool. ──
let surplus = Predicate::new().eq("kind", "surplus");
let forecaster = bb.read(&surplus).await.unwrap().len();
let tariff = bb.read(&surplus).await.unwrap().len();
assert_eq!(forecaster, SURPLUS_FACTS as usize);
assert_eq!(tariff, SURPLUS_FACTS as usize);
println!("forecaster: sees {forecaster} surplus facts (shared, non-destructive)");
println!("tariff agent: sees {tariff} surplus facts (same facts, concurrently)");
```

1. A `Predicate` selects facts by attribute; this one matches every surplus fact.
2. Readers do not coordinate with each other, and no reader can starve another.

### 3. Two executors claim, competitively

<a class="flow-step" id="step-3" href="#microgrid-flow" data-flow-step="3">▶ Show this step</a>

The community battery and the EV charger each loop on `claim`. A claim (`in`) takes the oldest matching
fact out of the pool under one lock, so when both ask at once, each fact goes to exactly one of them and
the other gets the next fact, or none.

<!-- snippet: mycelium-blackboard/examples/microgrid.rs#claim -->
```rust title="mycelium-blackboard/examples/microgrid.rs"
// ── Two storage executors compete (in): each surplus claimed by exactly one. ──
let claimed_ids: Arc<Mutex<Vec<mycelium_blackboard::ItemId>>> = Arc::new(Mutex::new(Vec::new()));
let mut handles = Vec::new();
for name in ["community-battery", "ev-charger"] {
    let (bb2, ids, pred) = (Arc::clone(&bb), Arc::clone(&claimed_ids), surplus.clone());
    handles.push(tokio::spawn(async move {
        let mut mine = 0u64;
        let mut empties = 0;
        loop {
            match bb2.claim(&pred).await.unwrap() {
```

1. Both executors run the same loop on the same predicate; there is no dispatcher choosing between them.
2. A claimed fact leaves the readable pool at once: readers no longer see it.

### 4. The winner acks: consumed once

<a class="flow-step" id="step-4" href="#microgrid-flow" data-flow-step="4">▶ Show this step</a>

The executor that won a fact uses it, then acks it. The ack is terminal: the board never hands that fact
out again, and a second ack of the same id is refused rather than counted twice.

<!-- snippet: mycelium-blackboard/examples/microgrid.rs#ack -->
```rust title="mycelium-blackboard/examples/microgrid.rs"
Some(Claimed { claim, fact }) => {
    // ... charge against the finite surplus ...
    ids.lock().await.push(fact.id);
    bb2.ack(claim).await.unwrap(); // consumed exactly once
    mine += 1;
    empties = 0;
}
```

1. A claim comes with a handle of its own, `claim`, beside the fact, and the ack names that handle. What an ack
   ends when a fact was handed out twice is on the [blackboard's page](../features/blackboard.md).
2. An executor that decides not to use a fact calls `release` instead, and the fact returns to the pool.

### 5. The pool drains, and the count checks out

<a class="flow-step" id="step-5" href="#microgrid-flow" data-flow-step="5">▶ Show this step</a>

When a claim finds nothing three times in a row, the executor stops. The example then checks the
exactly-once property directly: every posted fact was consumed, and no id appears twice.

<!-- snippet: mycelium-blackboard/examples/microgrid.rs#drain -->
```rust title="mycelium-blackboard/examples/microgrid.rs"
None => {
    empties += 1;
    if empties >= 3 {
        break; // pool drained
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
}
```

<!-- snippet: mycelium-blackboard/examples/microgrid.rs#verify -->
```rust title="mycelium-blackboard/examples/microgrid.rs"
// ── Verify the exactly-once invariant. ──
let mut ids = Arc::try_unwrap(claimed_ids).unwrap().into_inner();
ids.sort_unstable();
let unique = {
    let mut u = ids.clone();
    u.dedup();
    u.len()
};
assert_eq!(total, SURPLUS_FACTS, "every surplus fact is consumed");
assert_eq!(unique, ids.len(), "no surplus fact is claimed twice");
assert_eq!(ids.len(), SURPLUS_FACTS as usize, "exactly the posted facts, once each");
```

1. `total` sums what each executor reports; `ids` is every id either of them claimed.
2. The assertions fail the run, so the example exits non-zero if the property ever breaks.

## What to try next

- Add a third executor to the list in step 3. The facts spread across three winners, and the
  exactly-once check still holds.
- Raise `SURPLUS_FACTS` to a thousand. The two executors still consume each fact exactly once.
- Call `release` instead of `ack` for one fact, once. The released fact returns to the pool and is claimed
  again, and the check in step 5 fails on the repeated id: only an ack consumes a fact. (Release it every
  time it comes round and the run never ends, since the executors stop only once the pool is empty.)

## Where this matters

- [Developer](../develop/README.md): coordinating work through shared state, with no coordinator.
- [Operations](../operate/README.md): the live dashboard and its Ops Console link, for watching a
  pool fill and drain.
- [Security](../secure/README.md): who may claim. A claim can go through the claim door
  (`claim_in`), which decides it under a configured exposure rule before the fact moves.
- [Audit](../audit/README.md): the claim door's decision record, and the exactly-once check this
  example asserts.

## Tested by

- The CI job **Blackboard** runs `mycelium-blackboard/ci_smoke.sh`, which runs this example and checks
  its final line, on every change (✓).
- The CI job **Blackboard** also records the run with `microgrid_viz --record` and runs the recorder's tests
  (`cargo test --example microgrid_viz`), on every change (✓). The `docs-site` workflow records the
  animation at the top of this page the same way. Either fails if a check in "What this run shows" fails.
