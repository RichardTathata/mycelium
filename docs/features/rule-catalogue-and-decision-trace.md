# The rule catalogue and the decision trace

## What it is

The [rule catalogue](../guide/00-concepts.md#rule-catalogue) describes every decision point the substrate has, by a
stable id: what triggers it, what it reads with each input's scope and freshness, its typed outcomes and reasons, its
guards, its relations to other rules, and its code and tests. It is generated from the descriptors each crate
registers and gated in CI. The [decision trace](../guide/00-concepts.md#decision-trace) records, at the decision points
that are instrumented, what each one read, how it ended and why, against those ids. It is off unless a sink is
attached, changes no decision, reads no clock, draws nothing and never waits; at its bound the newest record is dropped
and counted, so a trace is a prefix plus its drop counts.

## When to use it, and when not

- **Use it when** you need to know why a node did what it did — why a stem installed, why a governor moved, why a
  signal was shed — from the node's own record rather than from its logs.
- **Not when** you want every decision point traced: most rules are catalogue only; the trace covers the stem
  provisioner, the membership governor, signal admission's refusals and sheds, and a schedule's runs and missed runs
  (`sched.run`, `sched.missed`), and the catalogue says which per rule.

## Turn it on

This feature is turned on in code; the catalogue needs nothing.

- `mycelium rules [--format md|json]`, in [`src/main.rs`](../../src/main.rs): the catalogue this build registers; the
  whole fleet's, the stem host's rules included, is the checked-in [rule catalogue](../reference/rule-catalogue.md).
  Its Markdown links a relation only to a rule it holds; one the stem host registers is named, `(registered by
  another crate)` (`a_partial_catalogue_links_only_to_the_rules_it_holds`).
- [`DecisionSink`](../../mycelium-core/src/decision.rs): the bounded sink, by records and bytes.
- [`with_decision_trace`](../../src/agent/mod.rs): attach a sink to a node before `start()` (the membership governor,
  signal admission, a schedule's decisions); a stem takes `--trace-dir`, a provisioner [`with_decision_trace`](../../mycelium-wasm-host/src/provisioner.rs).
- `mycelium explain <decisions.jsonl> [--catalogue …] [--format text|json]`: a trace rendered as what each decision
  point decided (an option given without its value exits 2 naming it — a trailing `--target` once explained every
  target; [deprecations § 172](../guide/deprecations.md#172-an-option-that-takes-a-value-and-has-none-is-a-usage-error-2410-engineering-review-er47)); `--format json` is one document, schema `mycelium.explain/1`
  ([the CLI's JSON documents](../reference/cli-json.md#mycelium-explain-decisionsjsonl---format-json--myceliumexplain1);
  `explain_a_trace_as_json_matches_its_golden` in [`tests/cli_json.rs`](../../tests/cli_json.rs)).
- A run recorded with `GOSSIP_RECORD_BUNDLE_DIR` — only in a binary built with `sim` — carries the trace into its
  bundle as `decisions.jsonl` beside `coverage.json` ([replay bundles](replay.md)).
- [`DecisionSink::record_repeating`](../../mycelium-core/src/decision.rs): for a decision that others can cause as often as they like. One
  record stands for all like it in a minute, and `DecisionSink::repeats` says how many followed; the first of the next minute says it too. Signals
  that arrived from another node and were refused or shed are recorded so. `stats_json` carries the counts.
- `admission_records_refusals_and_sheds_only_and_changes_no_delivery`, in
  [`mycelium-core/src/ops.rs`](../../mycelium-core/src/ops.rs): with a sink and without, the same delivery; a shed and
  a refusal recorded with their reasons, an admitted signal recording nothing.

## See it work

No runnable example exists: the [example index](../../examples/README.md#the-capability-matrix) has no row for the
trace. The end-to-end run is a test in
[`mycelium-wasm-host/src/provisioner.rs`](../../mycelium-wasm-host/src/provisioner.rs):
`the_trace_changes_no_decision_and_says_what_the_round_decided` — a provisioner with a sink and one without decide and
host identically, and the traced one says what it decided, in order. The catalogue itself is gated by its generator's
golden test, [`mycelium-wasm-host/tests/rule_catalogue.rs`](../../mycelium-wasm-host/tests/rule_catalogue.rs), which
fails when a descriptor moves and the checked-in catalogue does not.

## What it guarantees, and what it does not

- **A comparison keeps the tuple's fields apart, and fails closed on what it cannot classify**: a divergence on a
  record that dropped inputs is `indeterminate`, counted against `reproduces()` (engineering review ER32).

- No guarantee or rule id of its own: the catalogue lists the rules, and the trace changes none of them.
- **A member cannot fill the trace with signals that a node turns down:** at most 64 kinds of them are told apart at once, and at most a sixteenth of
  the trace's records are theirs until it is drained. After that a known kind is still counted, and a new one in `repeat_no_room`. Their text is cut
  to 64 bytes (`ten_thousand_refused_signals_leave_one_record_and_change_no_delivery`, in [`src/lib_tests.rs`](../../src/lib_tests.rs)). Nor can it
  make the trace lose other decisions, since counting takes a lock of its own
  (`counting_a_repeating_decision_and_keeping_another_share_no_lock`). What it can do is to take the 64 places, so that other refusals are only
  counted for a minute, or until the next drain. Under a flood on several connections a count
  is a lower bound: what two threads count at once may go to `repeat_contended`. A signal
  for another node is passed on and refused by nobody, so it leaves no record.
- **Not built:** a trace of the rules marked catalogue only; a trace that is complete under load (it is a prefix
  with drop counts); a whole agent's replay decision for decision beyond what the scheduler seam covers
  ([what-is-proven § a persisted node's recording](../operations/what-is-proven.md#persisted-node-s-recording-replays-decision)).
  An absent trace in a bundle reads *trace unavailable*, never *no decisions*. A catalogue entry's code and test
  citations are checked by review, not by a gate: `kv.expiry` cited a function and tests the tree did not have until
  its revision 2 ([gossip KV](gossip-kv.md)).
- **Evidence:** the ledger row
  [a live node's recording replays decision for decision](../operations/what-is-proven.md#live-node-s-recording-replays-decision).

## Go deeper

- **Guide:** [19 § Reading what a node decided](../guide/19-replay-and-simulation.md#reading-what-a-node-decided-the-decision-trace).
- **Runbook:** [diagnostics](../operations/diagnostics.md).
- **Design:** [`plans/guarantees-and-rule-catalogue.md`](../plans/guarantees-and-rule-catalogue.md).
- **Code:** [`mycelium-core/src/rule.rs`](../../mycelium-core/src/rule.rs) (the descriptor and its check),
  [`src/rules.rs`](../../src/rules.rs) (the substrate's rules), [`mycelium-core/src/decision.rs`](../../mycelium-core/src/decision.rs)
  (records and the sink).
