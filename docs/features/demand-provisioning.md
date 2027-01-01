# Demand-driven provisioning

## What it is

A node that needs a capability nobody provides declares a [requirement](../guide/00-concepts.md#requirement); the
requirement with no provider is [demand](../guide/00-concepts.md#demand). Every host running a
[provisioner](../guide/00-concepts.md#provisioner) sees the same demand and decides for itself: it checks it can run the
entry's [runtime kind](../guide/00-concepts.md#runtime-kind) within its budget and headroom, that a publisher it
trusts signed it, and — through [self-election](../guide/00-concepts.md#self-election) — rolls a damped probability
before acting, so not every host installs at once. The one that installs fetches, verifies, places and hosts the
artifact, advertises it, and keeps it only while its health holds; a provider that dies leaves demand again, and
another host installs. Restart is provisioning. The library never provisions on its own.

## When to use it, and when not

- **Use it when** what a fleet needs changes over time, and you want capabilities to appear where there is room for
  them rather than be placed by hand.
- **Not when** you need a capability up before anyone asks: demand follows a requirement; keeping providers live with no
  demander is a [presence band](presence-bands.md).

## Turn it on

A [stem](stem.md) with a `[hosts]` table runs the provisioner; the requirement is declared by whoever needs the
capability. The model host's [`examples/units/model_deploy/model-host.toml`](../../examples/units/model_deploy/model-host.toml),
which CI's wire-check reads, is a `[hosts]` table.

- `[hosts]` ([unit-file § hosts](../reference/unit-file.md#hosts)): `kinds`, `install_budget_bytes`, `headroom`,
  `trusted_publishers` (empty is refused unless `accept_unsigned = true`), `publisher_namespaces` (what each trusted
  key may provide: a key bound nowhere provides nothing, see the [upgrade note](../guide/deprecations.md#243-a-trusted-publisher-key-no-binding-names-is-refused-2450-1060-sr5)), `placement_root`,
  and the fuel and deadline bounds.
- On the needing side, a unit file's `[[requirement]]`, or
  [`declare_requirement`](../../src/agent/capability_handle.rs) in code.
- In code, [`Provisioner::new`](../../mycelium-wasm-host/src/provisioner.rs) and
  [`provision_round`](../../mycelium-wasm-host/src/provisioner.rs), with
  [`refresh_catalog`](../../mycelium-wasm-host/src/provisioner.rs) before each round (the catalogue is a snapshot taken at construction);
  [`with_install_rights`](../../mycelium-wasm-host/src/provisioner.rs) adds an allocation each install takes from,
  refused only under the `EnforceAllocated` control profile ([adaptive stability](adaptive-stability.md)).
- `wasm_component_full_lifecycle_install_invoke_shed_reinstall`, in
  [`mycelium-wasm-host/src/provisioner.rs`](../../mycelium-wasm-host/src/provisioner.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`provisioning`](../../examples/README.md#the-capability-matrix), the co-op's flagship: a requirement no depot meets
buffers work, a depot self-provisions a real WASM component and drains it, and when the provider is killed a standby
provisions again. CI runs it. [`mcp_toolgrowth`](../../examples/README.md#the-capability-matrix) grows an MCP tool the
same way.

## What it guarantees, and what it does not

- **Rules:** [`prov.demand_response`](../reference/rule-catalogue.md#provdemand_response),
  [`prov.self_election`](../reference/rule-catalogue.md#provself_election),
  [`prov.eligible`](../reference/rule-catalogue.md#proveligible),
  [`prov.rights_admission`](../reference/rule-catalogue.md#provrights_admission),
  [`prov.install`](../reference/rule-catalogue.md#provinstall),
  [`prov.advertise`](../reference/rule-catalogue.md#provadvertise),
  [`prov.health_pass`](../reference/rule-catalogue.md#provhealth_pass) and
  [`prov.withdraw`](../reference/rule-catalogue.md#provwithdraw). An unmet requirement is a reason to consider an
  install, never an instruction; an entry providing a capability in a namespace the substrate gives a meaning —
  `llm-meta`, `schedule`, `prov-shed`, `artifact`, `locality` — or claiming a plumbing mark (a role the fleet elects,
  `{x}.primary` and its kin; a provisioning tier; `reason/blob-cache`) is never installed, whoever signed it, nor
  staged by a stem (`reserved_namespace`, rev 6, SR9); a stem runs only the
  kinds its `[hosts].kinds` declares, and refuses an entry of any other kind at `prov.eligible` as `kind_not_declared`
  (rev 3) — an empty `kinds` installs nothing.
- **A name ending `.shadow` is the shadow lane's** (ER4-F2): a gossiped catalogue line providing one is dropped at
  load (`InstallableCatalog::from_kv`), with no trace; a catalogue built in code is refused by `provision_round`,
  traced `reserved_name` (`prov.demand_response` rev 4; rev 3 installed it, and it held the name a proposal is
  shadowed under — [shadow acceptance](shadow-acceptance.md)).
- **One live build per name, per provisioner** (ER4, R12-01). The name an entry serves — `{name}.shadow` in the
  shadow lane — is held from its reservation until its entry leaves the provisioner's map (a withdraw, a shed, a probe
  failure, a failed install, a stop). A second catalogue line for a held name, another digest, waits:
  `prov.demand_response` defers it `capability_already_held` (rev 2) and names the holder, and a presence floor reads
  the held name as answered. The check sits in the reservation's one hold, beside the `closed` check, so neither pass
  can start a sibling of the other's install (`a_sibling_build_does_not_start_on_the_next_round_while_the_first_installs`).
  A line whose artifact this node hosts as another capability is refused `artifact_hosted_as` and never served under a
  second name. A pull holds its name for as long as it runs: a first line that fails delays its sibling until it
  fails, and one that never resolves holds it until its install deadline (next).
- **The line installed is one that satisfies what was asked for** (ER20, R12-02). The demand pass reads each fresh
  requirement of the name with its attributes (`CapabilitiesHandle::requirement_filters`) and considers a line only
  for the requirements it satisfies, unmet when one of them has no provider that satisfies it; a line no requirement
  asks for is `no_matching_demand` (since `prov.demand_response` rev 3), as the presence pass already read its floor's
  filter. Before, a name-only filter stood in for every requirement, so the first line of the name was installed
  whatever edition was asked for (`the_demand_pass_installs_the_edition_that_was_asked_for`). One build per name still
  holds: while one edition is live here, a requirement for another edition of the name waits `capability_already_held`.
- **An install task that panics releases what it held** (ER4-F2): its reservation leaves the map and its name is
  freed; a watcher that sees the task's panic records `prov.install` `panicked` and ticks
  `mycelium_artifact_installs_failed_total{stage="panicked"}` (a runtime shut down with an install in flight records
  nothing)
  (`an_install_task_that_panics_releases_its_reservation_and_name`). A panic inside `spawn_blocking` was already an
  install error (`host`). The provisioner reads its lock through a poison, so a panic in an install's completion hold
  does not wedge later rounds.
- **An install is bounded** (ER4-F1). Each install — the source's read, verify, placement, activation — runs against a deadline,
  **an hour by default**, set by `[hosts].install_deadline_secs` ([unit-file § hosts](../reference/unit-file.md#hosts))
  or [`Provisioner::set_install_deadline`](../../mycelium-wasm-host/src/provisioner.rs). An install still running at
  it fails: `prov.install` records `deadline`, `mycelium_artifact_installs_failed_total{stage="deadline"}` ticks, and
  its reservation leaves the map, which frees `{ns}/{name}` for a later round or a sibling line
  (`an_install_past_its_deadline_fails_and_frees_its_name`). The deadline runs on the replay seam's timer. The blob
  runtime's pull stops at its next piece and leaves no temporary file
  (`a_blob_pull_past_its_deadline_leaves_no_temporary_file`). An entry activation (`[[activation]]`) still running at
  the deadline runs to its end — a command cannot be taken back — and what it hands back is refused: its health flag
  is cleared, so nothing re-probes it as live, and no install holds it
  (`an_activation_that_finishes_past_its_deadline_is_refused`); what the command loaded into the local runtime stays
  loaded, since a unit declares no unload. What the deadline bounds in practice is a custom `ArtifactSource` or
  `ArtifactRuntime`, and an activation hook: the in-tree sources read locally, and a stem pulls remote artifacts
  before it installs, in its staging step, which the deadline does not bound (below). The HTTP object-store source
  bounds each request: 10 s to connect, 30 s per read (`HttpLibrarySource::with_read_timeout`), so a server that
  accepts the connection and never sends the body fails the request rather than holding it
  (`a_server_that_never_answers_fails_the_request_at_the_read_timeout`).
- **Not built:** serving one artifact under two names — hosted state is keyed by content address, so a second signed
  name for the same bytes is refused `artifact_hosted_as`, by name, rather than served (aliasing, a later decision; ER4,
  ER20); two editions of one name live on one node (above); an upgrade — a live build stays live whether or not its line is still in the catalogue, and a
  replacement line waits until something withdraws the old build (retire-then-replace is a separate change, D4a of the
  engineering review); one build per name across provisioners — two provisioners on one node (two stems) hold names
  separately; stopping the work at the deadline — the install's future is dropped, but work it handed to a blocking
  thread runs on until that thread returns (a WASM component's compile, or a source read that blocks inside one
  call), and its result is discarded; an abandoned pull that had already finished leaves its placed file on disk
  (verified, reused by the next install); a stem's staging pull (`try_stage`, before any install) is not bounded by
  the install deadline, so one that hangs stalls that stem's provision round until it returns (a follow-up); a stale
  blob install — withdrawn, superseded, or a stopped stem's late install — still runs its activation command (a model
  load) before it is retired — a WASM install no longer serves at all until its hold activates it (ER5-F1, on
  [hosted components](hosted-components.md)); an exact count — self-election overshoots and corrects in later rounds; placement by anything but
  eligibility and the roll; install rights that bind under `Legacy`, `Observe` or `EnforceLocal` (they count what they
  would refuse); anything but WASM components and blobs.
- **Evidence:** the ledger row
  [every artifact-shaped co-op demo reaches the same outcome as stem nodes](../operations/what-is-proven.md#coop-demos-same-outcome-as-stems).

## Go deeper

- **Guide:** [let the fleet provide what is missing](../develop/a-fleet-that-grows.md); [tutorial 1, your first stem fleet](../guide/tutorials/01-first-stem-fleet.md).
- **Runbook:** [capability lifecycle § Watch — demand pulls the rest in](../operations/capability-lifecycle.md#5--watch--demand-pulls-the-rest-in)
  and [artifacts](../operations/artifacts.md).
- **Design:** [`design/artifact-library.md`](../design/artifact-library.md).
- **Code:** [`mycelium-wasm-host/src/provisioner.rs`](../../mycelium-wasm-host/src/provisioner.rs).
