# Declared activation

## What it is

An [activation](../guide/00-concepts.md#activation) is how a placed blob reaches a native runtime already on the node —
model weights into a model server, a binary into a supervisor. After a blob that provides `ns/name` is placed and
verified, the stem runs the unit file's `command`, then gates the capability on its `probe`: a failing first probe fails
the install and nothing is advertised, and the stem keeps re-running the probe, withdrawing the install when it fails so
a later round reinstalls. A command can name the placed file, its directory, its content address and a rendered copy in
which every `artifact:<hex>` reference is replaced by that artifact's placed path.

## When to use it, and when not

- **Use it when** a capability is served by a runtime the WASM sandbox cannot host — a model server, a native tool — and
  its bytes should still travel as a signed artifact.
- **Not when** the command is not one you would run yourself: it is the operator's, run with the stem's privileges
  unless the unit names a confinement profile ([confined activations](confined-activations.md)), and confinement
  narrows what a command reaches without making an untrusted command safe.

## Turn it on

Declare the activation in the host's unit file, with `"blob"` in `[hosts].kinds`. The model host's
[`examples/units/model_deploy/model-host.toml`](../../examples/units/model_deploy/model-host.toml), which CI's wire-check
reads, declares one for an Ollama model.

- `[[activation]]` ([unit-file § activation](../reference/unit-file.md#activation)): `ns`, `name`, `command` (an argv, no
  shell unless you name one), `probe` (empty means *the placed file exists*; 30 s timeout), `timeout_secs` (default
  300) and `resolve_artifact_refs`.
- The rendered copy has the placed file's mode, so it is never more open than that is.
- Placeholders `{path}`, `{dir}`, `{artifact}`, `{ns}`, `{name}`, and `{rendered}` only with `resolve_artifact_refs`;
  any other is refused. They are expanded in one pass: text a placeholder inserts is never expanded again (R14-05,
  `a_placeholder_inside_an_expanded_value_stays_literal`). Uninstalling the blob removes its `{path}.rendered` copy
  with the placed file; a stop keeps both (R14-06, `uninstall_removes_the_rendered_copy_with_the_placed_file`).
- The stem re-runs each probe every 10 s by default (`reprobe_every` in
  [`StemOptions`](../../mycelium-wasm-host/src/stem.rs)), at most eight at once.
- **A stopped or dropped stem ends its re-probe task** (ER5 PR 2): a round in progress starts no probe still waiting
  for a slot after the drop (`queued_reprobes_do_not_start_after_the_round_is_aborted`, and the ordering it rests on,
  `a_dropped_round_fails_a_waiting_acquire_before_a_freed_slot_can_reach_it`, in
  [`activation.rs`](../../mycelium-wasm-host/src/activation.rs)). **Not built:** a probe already running is not
  killed — it runs on the blocking pool and ends at its own timeout, at most two probe timeouts (60 s) when its
  confinement profile changes under it. Until it ends it can still write its `prov.probe` decision record, and it keeps
  that activation's egress proxy listening — up to 60 s after the stem is dropped.
- `a_failing_initial_probe_is_an_activation_error`, in
  [`mycelium-wasm-host/src/activation.rs`](../../mycelium-wasm-host/src/activation.rs).

## See it work

[Install a file, and keep its set-up on a short lead](../examples/repair-manuals.md) shows it as a moving diagram and
walks through the code of [`repair_manuals`](../../examples/README.md#the-capability-matrix), which CI runs on Linux on every change.

The [example index](../../examples/README.md#the-capability-matrix) lists
[`model_deploy`](../../examples/README.md#the-capability-matrix): real weights and a profile placed and activated into
Ollama, the profile's `artifact:` reference rendered to the weights' placed path; it needs Ollama, so it is a manual
run. The run CI does is `a_declared_activation_runs_after_placement_and_its_probe_gates_the_capability`, in
[`mycelium-wasm-host/src/stem.rs`](../../mycelium-wasm-host/src/stem.rs).

## What it guarantees, and what it does not

- **Rules:** [`prov.activation`](../reference/rule-catalogue.md#provactivation) — `activated`, or refused
  `command_failed`, `command_timed_out`, `reference_not_placed_yet`, `render_failed`, `confinement_unavailable`,
  `confinement_failed` or `egress_proxy_unavailable` — and, since rev 4 (SR10), `tool_name_held` for an installed
  `tool/{name}` component whose MCP name the node already serves, which is not bridged
  ([hosted components](hosted-components.md)); [`prov.probe`](../reference/rule-catalogue.md#provprobe) —
  `healthy`, or refused `initial_probe_failed`, `probe_failed`, `confinement_unavailable`, `confinement_failed` or
  `confinement_changed`. `command_timed_out` is the runner killing the command at its deadline and
  `reference_not_placed_yet` a reference with no placed file, each read from the runner's typed outcome, never from the
  error's text — which carries the command's stderr tail or a path (ER36, R14-07).
- **Not built:** a sandbox by default — an unconfined command runs with the stem's privileges and inherits its
  environment; the probe's health is the command's own exit code, not an observation of the runtime's behaviour.
- **Evidence:** the ledger row
  [every artifact-shaped co-op demo reaches the same outcome as stem nodes](../operations/what-is-proven.md#coop-demos-same-outcome-as-stems).

## Go deeper

- **Guide:** [09, security](../guide/09-security.md) on what an activation command may reach.
- **Runbook:** [capability lifecycle](../operations/capability-lifecycle.md) and [artifacts](../operations/artifacts.md).
- **Design:** decision D21 in [`plans/design-time-tooling.md`](../plans/design-time-tooling.md).
- **Code:** [`mycelium-wasm-host/src/activation.rs`](../../mycelium-wasm-host/src/activation.rs) (`hook`, `spawn_reprobe`).
