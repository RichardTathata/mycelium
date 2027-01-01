# Replay bundles

## What it is

A [bundle](../guide/00-concepts.md#bundle) is a recorded run a reviewer replays exactly: what the production code
asked for and what it received at every decision — clocks, named random streams, timers, scheduling, storage,
external inputs — plus the build identity, the configuration and, when there is one, the witness that failed. Each of
those decisions goes through a [seam](../guide/00-concepts.md#seam), a replaceable adapter behind which the same
production logic runs. A replay checks every request against the recording, so a changed build says where it first
departed rather than merely re-seeding. The `mycelium-sim` crate is the harness; the seams are off in every shipped
build.

## When to use it, and when not

- **Use it when** a failure must be reproduced by someone else, later, on another build, or a fix must be shown to
  remove a failure the bundle's witness records.
- **Not when** you need a multi-node schedule or task interleaving beyond one node's waits, or anything at runtime:
  a shipped build does not link the harness ([guide 19 § What this does not establish](../guide/19-replay-and-simulation.md#what-this-does-not-establish)).

## Turn it on

This feature is turned on in code: build with `sim` (on `mycelium`, which turns on `mycelium-core`'s `sim` and pulls
in `mycelium-sim`). Without it the seams compile to the calls they replaced.

- [`install`](../../mycelium-core/src/sim_seam.rs): install a recording or replaying kernel for this thread before
  the node starts; one thread per node, a current-thread runtime.
- [`Bundle`](../../mycelium-sim/src/bundle.rs): `new` over the trace, `witnessed_by` the assertion that failed,
  `write` to a directory; `can_prove_its_failure` before believing a green replay.
- The node binary built with `cli,sim` records a run when `GOSSIP_RECORD_BUNDLE_DIR` is set, writing the bundle at
  shutdown; the bundle has no witness.
- The snippet in [guide 19 § Recording a node](../guide/19-replay-and-simulation.md#recording-a-node-not-a-function)
  is lifted from a test rather than read by one.
- `the_divergence_names_the_first_departure_not_merely_that_one_happened`, in
  [`mycelium-sim/tests/divergence.rs`](../../mycelium-sim/tests/divergence.rs).

## See it work

[`replay_a_bundle`](../../examples/README.md#the-capability-matrix) in the [example index](../../examples/README.md#the-capability-matrix), which is
[play an evening again](../examples/replay-a-bundle.md): a bundle recorded and replayed, and a mistake in the code caught at
the first decision it changes. CI runs it, and CI also records the co-op fleet through the node binary's
`test --faults replay` and replays it decision for decision.

## What it guarantees, and what it does not

- **A bundle written over a used directory replaces it; a trace that cannot be written as lines is refused at write**
  (engineering review ER33).
- **A replayed ticker returns when the recording's did** (engineering review ER45): under the paused clock a ticker is
  anchored at its creation and, after a late tick, moves its deadline by its missed-tick behaviour (`Burst`, `Delay`,
  `Skip`) as `tokio::time::Interval` does — `a_replayed_ticker_keeps_tokios_next_deadline_rules`, in
  [`mycelium-core/src/sim_seam.rs`](../../mycelium-core/src/sim_seam.rs).
- **A shutdown replays as recorded, whatever each loop was doing when it came**: waiting, in the middle of a pass, not started yet, or
  ended by itself. The shutdown records its place among the loops' waits twice (`sim_seam::fence`), and a replay's shutdown waits for that
  place. Tests: `a_shutdown_replays_whatever_a_loop_was_doing`, in the same file, and `tests/faults_replay.rs` on a whole node. A loop must
  look at its stop first, which `scripts/check-stop-races.py` checks
  ([inventory §3.1.6](../design/replay-nondeterminism-inventory.md)). A wait inside a pass is not cut by the stop. An agent that is dropped
  without a shutdown stops its loops unrecorded.
- **A named random stream advances with every draw of a recording** (#891), per node, so its loops do not all wait the same
  jitter and its messages do not all carry the same nonce. A replay reads the recorded values, so an older recording replays as
  before, but for one of a node with a membership governor: its draws have a stream of their own now, and it is recorded again. Two tasks that draw from one stream depend on the order they draw in: the health monitor's jitter and the
  membership governor's have a stream each.
- **A bounded wait for work replays as recorded, whoever won it** (#833): `sim_seam::Deadline`, on every such wait of a cancelled
  call's path; work that does not come in the replay diverges by name, after a minute, and a recording older than this, of a run with a cancelled or
  repeated call, is recorded again ([inventory §3.1.7](../design/replay-nondeterminism-inventory.md)).

- No guarantee or rule id: replay is the repository's harness, not a node's runtime behaviour, so nothing in the
  [guarantee catalogue](../reference/guarantee-catalogue.md) describes it.
- **Not built:** a multi-node schedule; task interleaving beyond the scheduler seam's arms; a recording from a
  persisted node replayed decision for decision
  ([what-is-proven § a persisted node's recording](../operations/what-is-proven.md#persisted-node-s-recording-replays-decision)).
  A seam not on the [inventory](../design/replay-nondeterminism-inventory.md) is not captured, and the gate
  `scripts/check-sim-seams.sh` keeps new direct clock, random and file calls out of the three crates it scans.
- **Evidence:** the ledger rows [a recorded node replays without divergence](../operations/what-is-proven.md#replays-without-divergence)
  and [a live node's recording replays decision for decision](../operations/what-is-proven.md#live-node-s-recording-replays-decision).

### Capture a run of a node, and read it

A bundle is a directory with a fixed layout:

```text
bundle/
  build.json        # crate versions, commit, features, target, rustc
  config.json       # every config field per node, SECRETS REPLACED BY PLACEHOLDERS
  initial/          # disk images per node, or the fixture ids they came from
  inputs/           # every external input, in arrival order, REDACTED
  choices.trace     # the ordered choice log — the reproduction itself
  decisions.jsonl   # the decision trace: one record per decision the node took, by rule id
  coverage.json     # which rules were traced, and `trace_unavailable` where the sink was absent
  decisions.stats.json  # the sink's bounds and what it dropped (newest first, counted)
  witness.json      # the assertion that failed, and the toggle that makes it fail again
```

A bundle **without** `decisions.jsonl` + `coverage.json` means *trace unavailable*, never *no decisions*
(no sink was attached). Read one with
`mycelium explain <bundle>/decisions.jsonl --catalogue docs/reference/rule-catalogue.json`; the rule ids
are the generated [rule catalogue](../reference/rule-catalogue.md).

**Two operational rules, and neither is optional.**

**A bundle travels.** It goes to whoever is debugging, which may be outside the team that captured
it. `config.json` carries every field with bearer credentials and keys replaced by stable
placeholders, and `inputs/` is redacted — tokens, key sets, and model or tool responses. The threat
model's §6 governs what may not be redacted at all, which is a **protected-artefact class**: if a
reproduction genuinely needs it, the bundle does not leave the boundary that holds it.

> A bundle carrying a signing key is an incident, not an artefact.

**Check the witness before you trust a green replay.** `can_prove_its_failure()` is the call. A
bundle with no witness replays a run in which nothing went wrong, and reproducing that proves only
that the harness works. In the witness, a `null` toggle means *the failure needs no toggle* — it does
**not** mean nobody checked.

**Capture is not on by default and does not ship enabled — it is a build, then a variable.** The
seam routes through the kernel only under the `sim` feature, off in every shipped build. The node
binary built with `--features cli,sim` and started with **`GOSSIP_RECORD_BUNDLE_DIR=<dir>`** runs on
a current-thread runtime under the seams and writes the bundle there at shutdown (`SIGTERM`/`^C`;
`GOSSIP_RECORD_SEED` fixes the seed). The bundle carries **no witness** — it reproduces the run's
timing; whoever debugs it adds the assertion that failed — and its `config.json` is **empty**: the
node writes `build.json`, `choices.trace` and the three trace files, and the redacted config (secrets replaced, as above) is
attached by hand before the bundle travels. An *embedded* agent (your own binary)
records the way guide [19 § Recording a node](../guide/19-replay-and-simulation.md) shows; nothing
starts a recording on a node built without `sim`, and no route starts one at runtime.

### Reading what a node decided — the trace, the catalogue, `mycelium explain`

A node can keep a bounded **decision trace**: for each catalogued decision point
what it read, how it ended and the typed reason. The decision points are the generated
[rule catalogue](../reference/rule-catalogue.md) — an `instrumented` entry records, a `catalogue only`
entry does not, and `coverage.json` beside a trace says which. The trace is off unless attached, changes
no decision and never waits (a saturated sink drops the newest record and counts it). A stem writes it
with `mycelium-stem … --trace-dir <dir>` when it shuts down, on SIGINT or SIGTERM; the node
binary built `--features cli,sim` and started with `GOSSIP_RECORD_BUNDLE_DIR=<dir>` writes
`decisions.jsonl`, `coverage.json` and `decisions.stats.json` into the bundle beside `build.json` and
`choices.trace`. Read either with:

```bash
mycelium explain <dir>/decisions.jsonl --catalogue docs/reference/rule-catalogue.json [--target <capability-or-group>]
mycelium rules [--format md|json]     # the decision points *this binary* registers; the stem host's are in the reference
```

A bundle **without** `decisions.jsonl` means the trace was unavailable, never that nothing was decided.
Records the sink dropped are counted in `decisions.stats.json`, not shown.

## Go deeper

- **Guide:** [19, replay and simulation](../guide/19-replay-and-simulation.md).
- **Runbook:** [diagnostics § Capturing a replay bundle from production](#capture-a-run-of-a-node-and-read-it).
- **Design:** [`replay-nondeterminism-inventory.md`](../design/replay-nondeterminism-inventory.md).
- **Code:** [`mycelium-sim/src/`](../../mycelium-sim/src/lib.rs) (the kernel, the trace, the bundle) and
  [`mycelium-core/src/sim_seam.rs`](../../mycelium-core/src/sim_seam.rs) (the seams).
