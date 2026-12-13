# 19 · Replay & Simulation

Chapter 18 was about what an answer means. This one is about getting the *same* answer twice.

It is grounded in [`mycelium-core/src/sim_seam.rs`](../../mycelium-core/src/sim_seam.rs) (what
production calls) and the [`mycelium-sim`](../../mycelium-sim/) crate (what records and replays it).
The design record is
[`docs/design/replay-nondeterminism-inventory.md`](../design/replay-nondeterminism-inventory.md).
The runnable demonstration is
[`mycelium-sim/examples/replay_a_bundle.rs`](../../mycelium-sim/examples/replay_a_bundle.rs).

Two questions this chapter answers:

- **"It failed on the third run yesterday. Now what?"** You ship the recording. A bundle turns that
  sentence into *"effect 7 differs, and here is what changed"*.
- **"Can't I just save the seed?"** No, and this is the whole design. See below.

---

## The honest core: a seed is not a durable reproduction artefact

A run reproduced by re-seeding is reproducible **only while the code is unchanged** — which is
exactly when nobody needs it. The moment you edit the thing you are debugging, the seed replays a
different sequence of decisions and tells you nothing.

So the harness records something else: **what the production code asked for, and what it received.**
A replay checks each request against the recording. When the build has changed, that gives you the
question a reviewer actually has, which is *where did it first depart* rather than *does it still
fail*.

---

## What counts as a decision

Nine kinds, and the taxonomy is deliberate:

| Kind | What it records |
|---|---|
| `Rng` | a draw from a **named** stream |
| `Wall` | a wall-clock read |
| `Mono` | a monotonic-clock read |
| `Sched` | which branch a scheduling point took |
| `Chan` | a channel operation and what it returned |
| `Timer` | a deadline, and whether it fired |
| `Fs` | a storage effect, with content hash, target, offset and flags |
| `Input` | an external input — a token verification, a model reply, a tool response |
| `Fault` | an injected fault |

`Wall` and `Mono` are separate kinds on purpose, **because they fail differently**: wall time jumps,
monotonic time does not. Collapsing them would hide the class of bug where a clock stepped backwards.

---

## The seam, and what it costs production

Production never calls `SystemTime::now` directly. It calls the seam, and the `sim` feature decides
what that means:

- **Without `sim`** — every shipped build — the seam's body *is* the call it replaced. No
  indirection, no branch, no kernel.
- **With `sim`**, the read routes through a thread-local kernel.

That asymmetry is the design's price of admission: a harness that made production pay for its
existence would be refused on those grounds alone.

The cost of a thread-local rather than a passed-in handle is stated honestly in the module: **a call
that forgets the seam is invisible rather than a compile error.** That is precisely why
`scripts/check-sim-seams.sh` exists, holds a baseline of permitted call sites, and runs in `make
check`. Adding a direct clock, random or filesystem call fails the gate until it is routed or the
baseline changes in the open.

---

## A bundle is a recording plus what it takes to trust it

```rust
pub struct Bundle {
    build:   Build,                        // commit, version, features, target, rustc
    config:  BTreeMap<String, String>,     // secrets already replaced
    initial: BTreeMap<String, Vec<u8>>,    // per-node initial disk images
    inputs:  Vec<(String, Vec<u8>)>,       // external inputs in arrival order, redacted
    trace:   Trace,                        // the reproduction itself
    witness: Option<Witness>,              // the assertion it was captured to reproduce
}
```

The trace is the reproduction. Everything around it is what makes the reproduction *mean* something.

### Exact replay vs. scenario replay

`Build` is recorded because **exact replay is only meaningful against a pinned build**. Replay a
trace against the commit that produced it and you have an *exact* replay. Replay it against a
different commit and you have a **scenario** replay, which is a different and weaker claim.

Both are useful. The point is that the difference is *visible* rather than assumed, which is only
possible because the bundle carries the build that made it.

### The witness

```rust
pub struct Witness { assertion: String, toggle: Option<String> }
```

A bundle without a witness replays a run in which nothing went wrong, and reproducing that proves
only that the harness works. `Bundle::can_prove_its_failure()` is the check.

Read the optional toggle precisely. `None` means *the failure needs no toggle*. It does **not** mean
"we did not check" — a bundle whose witness is unknown is a bundle that cannot prove its own fix.

---

## What a divergence does

Two layers, two behaviours, and both are right:

- **The kernel returns a `Divergence`.** It carries both sides. It never guesses a result, and the
  value it returns on a match is always the *recorded* one, never a freshly computed one.
- **The production-side seam panics with it.** A clock read cannot return "the replay departed", and
  a replay that silently continued past a divergence would produce a run that is neither the
  recording nor an honest fresh run. The contract is to *stop*, and in a harness a panic is stopping.

---

## Run it

```bash
cargo run -p mycelium-sim --example replay_a_bundle
```

A food-rescue depot sweeps its surplus-food offers: read the clock, draw a scheduling jitter, journal
a verdict per offer. Small on purpose — the point is not the sweep, it is that the sweep's decisions
are reproducible. Step 4 injects a bug (it drops the grace window a depot allows for a late van) and
the replay localises it.

**The example is careful about whose bug it is.** The injected fault is the example's own, not the
library's. Injecting a fault into the library itself is a test-only affordance and stays that way.

---

## The gate that proves it detects rather than re-seeds

`mycelium-sim/tests/divergence.rs` records a run, replays it with **one storage record's bytes
changed at equal length**, and requires a divergence.

Equal length is the load-bearing part. A harness that only noticed a length change would pass a
weaker test while detecting nothing about content, and a harness that passes the equal-length test
unchanged is not detecting divergence — it is re-seeding.

---

## Recording a node, not a function

The example above installs the seams around a free function. A **node** — an agent, a companion —
records the same way, with three more facts: the kernel is per thread, so one thread per node; the
`sim` feature must be on in *your* build (`mycelium = { …, features = ["sim"] }` — off in every
shipped build); and the clock is paused for the replay. This is what the commitment crate's own test
does (`mycelium-commitment/src/lib.rs`, the whole-node recording), lifted out:

```rust
use mycelium::sim_seam::{install, take, SimContext};
use mycelium_sim::{seams::Sources, Bundle, Kernel};

// Record: one current-thread runtime, the seams installed before the node starts.
install(SimContext { kernel: Kernel::recording(), sources: Sources::seeded(seed, wall_ms),
                     node: "depot-north".into(), offsets: Default::default() });
run_the_node().await;                                   // every choice goes through the seams
let ctx = take().expect("the recording");
Bundle::new(ctx.kernel.trace().clone())
    .witnessed_by("the assertion that failed", Some("the toggle that makes it fail again".into()))
    .with_attachment(mycelium_sim::bundle::DECISION_ATTACHMENT, sink.to_jsonl().into_bytes()) // if a sink was attached
    .write(&dir)?;

// Replay: the same node, the bundle's trace, the wall clock held still.
mycelium::sim_seam::pause_clock_for_replay();
install(SimContext { kernel: Kernel::replaying(bundle.trace.clone()), .. });
run_the_node().await;                                   // a divergence panics, naming the choice
take(); mycelium::sim_seam::resume_clock_after_replay();
```

The node binary has the same recipe built in, **under `sim` only**: a build with
`--features cli,sim` started with `GOSSIP_RECORD_BUNDLE_DIR=<dir>` runs on a current-thread runtime
under the seams and writes the bundle at shutdown (`GOSSIP_RECORD_SEED` picks the seed) — the
operator's capture path, [diagnostics.md § Capturing a replay bundle](../operations/diagnostics.md).
An embedded agent records the way this section shows; there is no route or config field that starts
a recording on a node built without `sim`. The scheduler seam (v2.9.0) is what makes a whole node
replay without divergence; before it, task interleaving diverged. **A whole agent replays decision
for decision** since 2026-10-03: a live node recorded with a decision sink had diverged at the kernel's 20th
choice (two periodic loops' ticks due at one instant, in tokio's order) until the seam's second arm — a tick
that is not the next recorded choice waits its turn (`docs/design/replay-nondeterminism-inventory.md` §3.1.2).

## Reading what a node decided: the decision trace

A recording says what happened; the **decision trace** says what each decision point *decided* and why
— the rule (from the [rule catalogue](../reference/rule-catalogue.md)), what it read, how it ended and
the typed reason, what it caused. It is off unless a decision point is handed a sink, it changes no
decision (it reuses the values the code already produced, reads no clock, draws nothing, never waits),
and it is bounded: at its bound the newest record is dropped and counted, so a trace is a prefix plus
its drop counts. Today the instrumented decision points are the stem provisioner's (including a placed blob's
activation and probe, under the install's token), the membership governor's
(`GossipAgent::with_decision_trace`, before `start()`), and signal admission's refusals and sheds; a
recording made with `GOSSIP_RECORD_BUNDLE_DIR` carries the trace into its bundle; the [rule catalogue](../reference/rule-catalogue.md) says which, per rule:

```bash
mycelium-stem --units examples/units/model_deploy/model-host.toml --library ./artifacts --trace-dir ./trace
# (`--units` takes one unit file, not a directory)
# … on shutdown: ./trace/decisions.jsonl, decisions.stats.json, coverage.json
mycelium explain ./trace/decisions.jsonl --catalogue docs/reference/rule-catalogue.json
```

An embedded node attaches the sink itself — one sink, before `start()`; a second attach warns and is
ignored — and writes it out when it chooses:

```rust
use std::sync::Arc;
use mycelium::decision::{DecisionSink, SinkConfig};

let sink = Arc::new(DecisionSink::new(SinkConfig { max_records: 4096, max_bytes: 1 << 20, max_input_bytes: 256 }));
agent.with_decision_trace(Arc::clone(&sink));          // GossipAgent::with_decision_trace(&self, Arc<DecisionSink>)
agent.start().await?;
// … later, or at shutdown:
std::fs::write("trace/decisions.jsonl", sink.to_jsonl())?;
std::fs::write("trace/decisions.stats.json", sink.stats_json())?;

// A stem host hands the same sink to its provisioner through the options:
let opts = mycelium_wasm_host::StemOptions { trace: Some(Arc::clone(&sink)), ..Default::default() };
```

`SinkConfig::default()` is 4096 records, 1 MiB, 256 bytes per input value; at either bound the newest
record is dropped and counted in `stats()`. A node built with `sim` and started with
`GOSSIP_RECORD_BUNDLE_DIR` does all of this for you and writes the three files into the bundle.

**Adding a decision point.** A catalogue entry is a `RuleDescriptor` in `mycelium::rules::RULES` (or the
wasm host's `rules::RULES`) — copy `kv.expiry` in `src/rules.rs` as the template; `rule::check` refuses an
id that is not `subsystem.name`, a relation to an unknown id, or a `tests:` name that does not exist as a
`fn` in the tree. Then `UPDATE_RULE_CATALOGUE=1 cargo test -p mycelium-wasm-host --features stem --test
rule_catalogue` regenerates the reference and the gate keeps it current. Only an entry whose code records
through a `DecisionSink` is `Instrumented`; the rest are `CatalogueOnly`, and `coverage.json` says which.

A bundle can carry the trace as `decisions.jsonl` beside `coverage.json`, which says which rules it
*could* have recorded; a bundle without them means **trace unavailable, never no decisions**. Two
traces compare on the canonical tuple — rule and revision, trigger, target, outcome, reason — and a
divergence whose records read gossiped or sampled inputs is reported *unattributable*: the seams do
not cover that input, so the trace cannot say whether the decision or its world changed.

## Reading a run across journals: correlation and closure

A decision trace is one node's. A run that crosses nodes is read by the two [causal fields](00-concepts.md#causal-records)
a request carries into every record its work produces (adopter-surface X4): `correlation`, one key segment grouping
the records of one run, and `parent`, the content hash of the record this work depends on — the hash a decision
record's `journal_sha256` cites, which a door forwards as the parent of the work it starts. `mycelium explain
--correlation <id> <journals and traces…>` renders one run as one chain across the files it is given; `mycelium
explain --closure <hash> <files…>` renders the [dependency closure](00-concepts.md#closure) of one record — every
record that names it, or names one that does — marking each line *captured*, *reconstructed* or *unattributable*,
naming every hole (a journal it was not given, a record a lenient journal lost), stopping at a federation edge, and
saying first when it was given fewer journals than the fleet has nodes. The [causal records feature
page](../features/causal-records.md) has the doors that carry the fields; [selective recovery](../features/selective-recovery.md)
is the closure read in anger, from a lost acknowledgement.

## Sending the records to a collector: spans, not evidence

A fleet that already runs an OpenTelemetry collector can see its records there, as spans (adopter-surface Y4). A
[`SpanCollector`](../../src/span_export.rs) reads the decision sink through its tap — a bounded copy the sink sends
after releasing its own lock, so collecting never makes a decision point drop a record — and the evidence journal by
cursor, draining neither; `span_export::otlp` (feature `otel`) sends the spans through a batch processor on a thread
of its own, so a slow or unreachable collector drops spans and never stalls the caller. The embedder decides when to
collect — nothing here runs a loop:

```rust,ignore
use std::sync::Arc;
use mycelium::span_export::{otlp, SpanCollector};

let provider = otlp::provider("http://collector:4317", otlp::EXPORT_TIMEOUT)?;  // OTLP/gRPC, inside a Tokio runtime
let mut spans = SpanCollector::new()
    .with_decision_sink(Arc::clone(&sink), 4096)?                  // the Arc<DecisionSink> the decision points hold
    .with_evidence_journal("/var/lib/node/evidence.log");          // the path `with_evidence_journal` opened (`gateway` + `tls`)
// on the embedder's own schedule:
let got = spans.collect()?;
otlp::export(&provider, &got.spans);                               // enqueues; never waits on the collector
// got.dropped: decisions the sink dropped since the last call, by reason — they have no span
```

A sink nothing drains stops keeping records at whichever bound it reaches first — `max_records` (4096 by default)
or `max_bytes` by its estimate (1 MiB by default; with records of a few hundred bytes, after a few thousand) — and
later decisions are dropped and have no span; `collect` says how many, by reason. The provider's `shutdown()` flushes
within the timeout, but not when its queue is full, and a span the full queue dropped is counted nowhere this crate
can read. The correlation is the caller's id, sent as given — keep personal data out of it. The snippet is compiled
as a test (`the_guide_19_snippet_is_this_code` keeps the two the same).

A span carries the record's identity and outcome and nothing else: `correlation`, `parent`, the rule and its
revision (an evidence record's enforcement point and policy revision), the outcome, a decision's typed reason, and
the record's content hash. **Never** its inputs, target or effect, an evidence record's subject, resource,
arguments, checked constraints, prose reason or mandate, nor the audit chain's links — the type has no field for
them. Every record of one run is one trace (its id derives from the `correlation`), and a record with a correlation
names its parent as its span's parent in that trace — unchecked, so a parent from another run shows as a missing
parent in a viewer; the full hash is in `mycelium.parent` either way.

**A span is not evidence.** A span store holds what a collector was sent. What was enforced is the record itself:
take the span's `mycelium.record_sha256` to the node that wrote it and read the record there — over its gateway,
`GET /gateway/records/decision/{sha256}` or `GET /gateway/records/evidence/{sha256}` (by the span's `mycelium.source`;
scope `audit:read`, feature `compliance`), or with `mycelium explain --closure <hash>` over that node's journal and
trace. The route answers the record's exact bytes (`record_b64`): SHA-256 over them is the span's hash, which the holder
recomputes; for an evidence record it also names the reference record in the node's signed audit stream that cites the
hash, and whether that record verifies. A decision record is not chained. Decisions are read from the sinks
registered with the route — the agent's own, and any other given to `GossipAgent::with_decision_record_source` (a stem
provisioner's) — through a tap, never the sink's lock, and from a trace the embedder declares
(`GossipAgent::with_decision_trace_file`). *Not found* is `never_existed` (evidence only, scoped to the journal as
opened), `not_written`, or `undetermined` with the meanings the node cannot rule out — always so for a decision, which
may sit in a sink the route was never given ([`audit.md` §3a](../operations/audit.md#3a-a-record-by-its-hash-the-spans-reference)). The guarantee report says so in
[`trace.spans_not_evidence`](../reference/guarantee-catalogue.md). The [span export feature page](../features/span-export.md)
has what is not built.

## What this does not establish

- **Not a multi-node schedule.** The scheduler seam's first arm covers one node's waits.
- **Not task interleaving** beyond that.
- **Not that a trace proves a fix.** A bundle with no witness replays a run in which nothing went
  wrong. Check `can_prove_its_failure()` before believing a green replay.
- **Nothing in production.** The crate governs this repository's own harness and prevents nothing at
  runtime; a shipped build does not link it.

The checked-in corpus bundle for the real write-ahead-log race lives in
`mycelium-core/tests/replay-corpus/` and is replayed by its own test rather than by the example,
because reproducing that failure means removing a durability fix, and the switch that does so is
test-only on purpose. A binary that could disable a durability fix would be a data-loss switch.
The repository's own corpus, `tests/replay-corpus/`, holds recordings of the root crate: X9's selective recovery
(`tests/faults_recovery_replay.rs`) and a node running a `[[schedule]]` — holding it, deciding a missed run and
running it (`tests/schedule_replay.rs`). Each is replayed by a process other than the one that recorded it, which is
what makes a seed shared within one process — a hasher's, say — show up as a divergence.

---

## Where to go next

| You want | Read |
|---|---|
| the coverage map: every nondeterministic read and which seam owns it | [`design/replay-nondeterminism-inventory.md`](../design/replay-nondeterminism-inventory.md) |
| the seam surface production calls | [`mycelium-core/src/sim_seam.rs`](../../mycelium-core/src/sim_seam.rs) |
| what a receipt means, since replayed runs produce the same ones | [18 · Contracts & receipts](18-contracts-and-receipts.md) |
| the crate's own module map | [`mycelium-sim/`](../../mycelium-sim/) |
