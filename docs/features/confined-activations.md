# Confined activations

## What it is

An `[activation.confine]` table runs an [activation](../guide/00-concepts.md#activation)'s command and probe under OS
confinement — Seatbelt on macOS, Landlock with seccomp on Linux — instead of with the stem's own privileges. The
command reads only the system set, the placement directory and the paths it declares, writes only its declared write
paths, connects only to its declared TCP ports (and, with egress, its proxy), and starts with a cleared environment. A
profile this node cannot apply refuses the activation by name and runs nothing — never unconfined. An empty table is
the strictest profile: the placement directory read-only and no network.

## When to use it, and when not

- **Use it when** an activation command should not be able to read the node's keys or configuration, write outside its
  directory, or reach the network beyond what it names.
- **Not when** you need resource limits — CPU, memory, processes — or limits by address and path: those are not built
  (row M of the [post-360 plan](../plans/post-360-hardening.md)); and on Linux a `localhost:<port>` is refused, because
  Landlock limits a port, not an address.

## Turn it on

Add the table to each `[[activation]]` in the unit file; the stem attaches, before its node starts, the assessor behind the core guarantee that reports it (`attach_before_start`). A stem that runs activations with no assessor attached is refused under a profile requiring `stem.activation_*`, and warned and counted otherwise.

- `[activation.confine]` ([unit-file § activation.confine](../reference/unit-file.md#activationconfine)): `backend`
  (`auto`, `seatbelt` or `landlock`), `read`, `write`, `connect` (`localhost:<port>` or `*:<port>`; a hostname is
  refused — name it under egress), `egress`, and `env` (variables passed through to the cleared environment).
- Paths are absolute or start with `{dir}` or `{path}`, with no `..`; each must exist when the activation runs.
- An unknown key in the table, the `[[activation]]` or the file is refused at load, so a misspelt table cannot load as
  no profile ([deprecations §49](../guide/deprecations.md#49-a-unit-file-with-an-unknown-key-is-refused-not-read-without-it-2350-post-360-plan-row-m)).
- Hosts reached by name go through the [activation egress proxy](activation-egress-proxy.md).
- `a_confined_activation_reads_and_writes_only_what_its_profile_names`, in
  [`mycelium-wasm-host/src/activation.rs`](../../mycelium-wasm-host/src/activation.rs): CI sets
  `MYCELIUM_CONFINE_LIVE_REQUIRED`, so it fails rather than skips where the backend is missing.

## See it work

[Install a file, and keep its set-up on a short lead](../examples/repair-manuals.md) shows it as a moving diagram and
walks through the code of [`repair_manuals`](../../examples/README.md#the-capability-matrix), which CI runs on Linux on every change.

The run inside a stem is `a_confined_activation_runs_in_a_stem_and_the_stem_says_which_applies`, in
[`mycelium-wasm-host/src/stem.rs`](../../mycelium-wasm-host/src/stem.rs); the backends themselves are hook-level tests in
[`mycelium-wasm-host/src/activation.rs`](../../mycelium-wasm-host/src/activation.rs), such as
`a_confined_activation_reaches_only_its_declared_tcp_ports`, run by CI on Linux (Landlock and seccomp) and on macOS
(Seatbelt).

## What it guarantees, and what it does not

- **Guarantee:** [`stem.activation_confined`](../reference/guarantee-catalogue.md#stem.activation_confined), a core
  guarantee since SR3: the node declares it, and resolves it from the activation assessor the stem attaches before its
  node starts (`attach_before_start`, which `mycelium-stem` runs and its `--doctor` runs too). A node with no stem reads it
  `not_applicable`. `Stem::start` takes an agent already started, so code that embeds a stem calls
  `mycelium_wasm_host::attach_before_start(&agent, &units)` itself, before `start()`; a registration of the id is refused,
  as any core id's is. It is `enforced` when every
  `[[activation]]` names a profile this node can apply, `not_configured` when one is unconfined or names one it cannot,
  `not_applicable` with none. **`secure-single-domain` rev 7 and `secure-multi-domain` rev 3 require it, and their later revisions** (SR3,
  [deprecations §234](../guide/deprecations.md#234-the-capability-hosts-confinement-2440-sr3)): under either, a
  stem with an unconfined activation is refused at `start()`. *Can apply* is asked of the platform: Landlock's arm asks the kernel; Seatbelt's launches
  `/usr/bin/true` under an allow-all profile, so a stem that is itself inside a Seatbelt sandbox (an agent harness, an
  App Sandbox parent), where `sandbox-exec` cannot apply another, reads `not_configured` and refuses its confined
  activations `confinement_unavailable` (ER36, R15-02; `deprecations.md` §217). The process keeps one answer, and only a
  definitive one (the launch ran and exited); a timeout or a launch that could not start reads unavailable for now and
  is asked again no sooner than 60 s later, never on an async caller's thread — `mycelium-stem` settles it
  (`activation_sandbox::settle_seatbelt`) before attaching, and code that embeds a stem does the same
  before `Stem::start`. The guarantee resolves when it is read, from the answer `prepare_with` reads, so the two agree (`confinement_assessment` in
  [`mycelium-wasm-host/src/activation_sandbox.rs`](../../mycelium-wasm-host/src/activation_sandbox.rs)).
- **Rules:** a profile that cannot be applied is [`prov.activation`](../reference/rule-catalogue.md#provactivation)'s
  `confinement_unavailable` or `confinement_failed`. A re-probe re-resolves a declared path that was replaced, and the
  install stays live; a re-resolution that is refused — a planted symlink among them — is
  [`prov.probe`](../reference/rule-catalogue.md#provprobe)'s `confinement_failed`, and `confinement_changed` means a
  declared path changed around every one of the re-probe's attempts (two), so its verdict is not trusted.
- **Not built:** resource limits; limits by address or path; the OpenShell backend (decided *skip for now*,
  2026-10-17); under Landlock no DNS, so a name resolves only through `/etc/hosts`. Confinement narrows what a command
  reaches; it does not make an untrusted command safe.
- **Evidence:** the ledger row
  [an activation command runs under its confinement profile](../operations/what-is-proven.md#activation-command-runs-under-confinement-profile).

## Go deeper

- **Guide:** [09 § Credentials attached at egress](../guide/09-security.md#credentials-attached-at-egress), for the egress
  half.
- **Runbook:** [unit-file § activation.confine](../reference/unit-file.md#activationconfine) holds the per-backend
  table; there is no separate runbook.
- **Design:** no design record; row M of the [post-360 plan](../plans/post-360-hardening.md) is the record.
- **Code:** [`mycelium-wasm-host/src/activation_sandbox.rs`](../../mycelium-wasm-host/src/activation_sandbox.rs) (the
  backends and the guarantee) and [`activation.rs`](../../mycelium-wasm-host/src/activation.rs).
