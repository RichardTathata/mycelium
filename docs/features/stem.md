# The stem node

## What it is

A [stem](../guide/00-concepts.md#stem) is a generic node that declares from its unit file and holds nothing
application-specific at deploy time. It advertises every `[[capability]]` the file names, declares every
`[[requirement]]` and defines every `[[group]]`; with a `[hosts]` table it also runs a provisioner that installs signed
artifacts — WASM components and blobs — when the fleet's demand or a presence band calls for them, and withdraws them
when it no longer does. A stem fleet is many stems from one image, each holding only its own file. `[[lane]]`,
`[[mandate]]` and `[[rule]]` are vocabulary for the offline check and the evaluator; a stem does nothing with them at
runtime and says so once at start — unless its configuration's `[authority]` names its unit, when `start()` builds the
evaluator from that unit's `[[rule]]`s (below).

## When to use it, and when not

- **Use it when** capabilities should come and go with demand on generic hosts — a model, a tool, a component — and
  you would rather publish an artifact than roll an image.
- **Not when** the capability is new native code: only WASM components and blobs for a runtime already on the host load
  dynamically, so anything else is a new image and a rolling upgrade
  ([capability lifecycle § What this page does not claim](../operate/capability-lifecycle.md#limitations)).

## Turn it on

Run the `mycelium-stem` binary — published in every release tarball and the image, built with
`stem,gateway,llm,object_store,compliance` — with a unit file; from source, build `mycelium-wasm-host` with its `stem`
feature.

The co-op's provisioning declarations, such as
[`examples/units/provisioning/provider-a.toml`](../../examples/units/provisioning/provider-a.toml), are among those the
stem-examples Docker suite runs as stems, in a path-filtered workflow (`cluster-suites.yml`).

- `mycelium-stem --units <file>`, with `--library` (a directory or object-store URL; without it, artifacts are pulled
  over the mesh), `--config`, `--peers`, `--tick-ms`, `--self-elect` and `--trace-dir`
  ([capability lifecycle § Running a stem](#building-and-starting-a-stem)); an option given
  without its value, or followed by another option, exits 2 naming it
  ([deprecations § 172](../guide/deprecations.md#172-an-option-that-takes-a-value-and-has-none-is-a-usage-error-2410-engineering-review-er47)).
- **Credentials and authority:** with [`compliance`](../../mycelium-wasm-host/Cargo.toml) (in the published set), a
  stem's configuration takes named and scoped gateway tokens, `[oidc]` and
  [`[authority]`](declared-authority.md); a stem built without it refuses each at start by name. `compliance` brings
  `[gateway_tls]` too. Every stem takes `[tls]` and can join an mTLS fleet, whatever its features. The stem calls
  `GossipAgent::start()`, so `[authority]` is planned and attached there — the evaluator from the unit's `[[rule]]`s,
  the execution authority, provider enforcement and the evidence journal — as on the `mycelium` binary
  (`a_compliance_stem_starts_with_a_token_table_and_attaches_its_authority`, in
  [`mycelium-wasm-host/tests/stem_compliance.rs`](../../mycelium-wasm-host/tests/stem_compliance.rs)).
- The `[hosts]` table ([unit-file § hosts](../reference/unit-file.md#hosts)) is what makes a stem install anything;
  without it, it only declares ([demand-driven provisioning](demand-provisioning.md)).
- In code, [`Stem::start`](../../mycelium-wasm-host/src/stem.rs) with [`StemOptions`](../../mycelium-wasm-host/src/stem.rs).
- `the_stem_fleet_fills_a_presence_floor_and_reheals`, in
  [`mycelium-wasm-host/src/stem.rs`](../../mycelium-wasm-host/src/stem.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`first_stem_fleet`](../../examples/README.md#the-capability-matrix): three generic hosts keep two providers of a
signed echo component, invoked by discovery, and recover when one goes. CI runs it, and the
[first tutorial](../guide/tutorials/01-first-stem-fleet.md) walks it.

## What it guarantees, and what it does not

- No guarantee id of its own, and it registers none: the stem **attaches before `start()`**
  (`mycelium_wasm_host::attach_before_start`, SR3) the capability host's policy from its `[hosts]` — behind the core
  guarantees [`host.component_bounded`](../reference/guarantee-catalogue.md#host.component_bounded), [`host.component_no_ambient`](../reference/guarantee-catalogue.md#host.component_no_ambient) and [`host.install_signed`](../reference/guarantee-catalogue.md#host.install_signed)
  ([hosted components](hosted-components.md)), and [`host.install_namespaced`](../reference/guarantee-catalogue.md#host.install_namespaced)
  (SR5: it binds its provisioner and its publish route to `[hosts].publisher_namespaces`, and warns at start naming the
  trusted keys no binding names, whose lines it refuses `namespace_not_bound` at both passes, the route and staging —
  [upgrade note](../guide/deprecations.md#243-a-trusted-publisher-key-no-binding-names-is-refused-2450-1060-sr5), [signed catalogue](signed-catalogue.md)) — and the assessor behind the core [`stem.activation_confined`](../reference/guarantee-catalogue.md#stem.activation_confined) and
  [`stem.activation_egress`](../reference/guarantee-catalogue.md#stem.activation_egress) (the [activation pages](declared-activation.md)); `mycelium-stem --doctor` runs the same
  attachment. Its provisioning rules are [demand-driven provisioning](demand-provisioning.md)'s.
- **Under `secure-single-domain` (rev 8) or `secure-multi-domain` (rev 4) a stem must meet the six ids those revisions require** — SR3's five
  ([upgrade note](../guide/deprecations.md#234-the-capability-hosts-confinement-2440-sr3)) and `host.install_namespaced`, which resolves as `host.install_signed` does and so asks nothing more ([upgrade note](../guide/deprecations.md#246-the-production-profiles-require-hostinstall_namespaced-2450-1076)): `start()` refuses,
  naming the guarantee and the setting, a `[hosts]` that trusts a non-operator publisher without `fuel_per_call`, sets
  `accept_unsigned` or a `call_deadline_ms` above 60 000, and an `[[activation]]` without an `[activation.confine]` this
  platform can apply — on Linux, one with `[activation.confine.egress]` too (Landlock bounds a port, not an address). A
  stem with no `[hosts]` and no `[[activation]]` reads them `not_applicable`. Shown by
  `a_stem_without_agent_fuel_is_refused_under_secure_single_domain`, in
  [`mycelium-wasm-host/src/secure_profile_tests.rs`](../../mycelium-wasm-host/src/secure_profile_tests.rs), with its
  control runs (the same stem with `fuel_per_call` starts; one with no `[hosts]` starts). `Stem::start` refuses a unit
  whose `[hosts]` or `[[activation]]`s differ from what was attached, so the report describes what runs
  (`a_stem_whose_activations_differ_from_the_attached_assessor_is_refused`). Check a stem with
  `mycelium-stem --doctor`: `mycelium doctor` does not read the unit.
- **A stop and a drop stop what the stem installed** (ER5, R14-01). `Stem::stop()` waits for the ticker, which ends
  in `Provisioner::shutdown()`; dropping the stem aborts the ticker, and the provisioner it owned does the same as it
  drops. Either way every advertisement the provisioner made is withdrawn and every install is **retired**: its serve
  loop stops, so a stem started again on the same node dispatches only to the build it installs. Until this fix a
  stopped stem's WASM serve loops kept their receivers, and a call reached the retired build as well as the current
  one (`a_restarted_stem_dispatches_only_to_the_current_build`, `a_dropped_stem_stops_serving_its_installs`, in
  [`stem.rs`](../../mycelium-wasm-host/src/stem.rs)).
  - **Placed bytes are kept on a stop**, so the next start reuses a placed blob; they are removed only on a withdraw,
    a shed or a probe failure (`a_stopped_stem_keeps_its_placed_blob_and_a_withdraw_removes_it`) — and only by the
    install that owns the file (ER5-F2): an install withdrawn while it pulled, which finishes after a newer reservation
    of the same artifact placed or reused `{place}/{hex}`, leaves that file where it is
    (`a_stale_blob_install_does_not_remove_the_file_a_newer_reservation_placed`).
  - **A call already running when its install retires finishes and is answered**, bounded by the host's call deadline.
    What was still queued at the retiring install is answered three ways (D5c): a request still awaiting a deferred
    provider check (a `gateway` build with `tls`) is refused `authority_not_established`; a bridged MCP tool call gets
    an immediate error, *the component is no longer served*; a mesh request already queued at the receiver is not
    answered, and its caller times out — `DeliveryUnknown`, never a negative — and may ask again.
  - **An install still in flight at the stop is not waited for** (D5a): its `{ns}/loading` tier is withdrawn at the
    stop and the rest of its pull advertises nothing — and a stopped tier withdraws only its own step, never a live
    sibling's (every install in a namespace advertises one `cap/{node}/{ns}/loading` key; ER5-F3,
    `a_stopped_loading_tier_does_not_mask_a_live_siblings`); when it finishes it is not advertised and not served, and a
    blob keeps the file it placed (`an_install_that_finishes_after_shutdown_is_not_advertised_or_served`,
    `a_blob_pulling_at_shutdown_stops_its_loading_tier_and_keeps_its_file`, in
    [`provisioner.rs`](../../mycelium-wasm-host/src/provisioner.rs)).
  - **Not built:** an install in flight at the stop runs to its end — install tasks are not aborted (a blocking pull
    cannot be stopped, and an abort would leak its temp file) — so a late blob install still runs its activation
    command (an `ollama create`, say) after the stop, before it is retired.
  - **A drop ends the stem's own tasks as `stop()` does** (ER5 PR 2): the `[[activation]]` re-probe task, the
    `[[serve]]` task (which retracts the skills it registered) and the mesh path's peer-serve task are each held by a
    guard that aborts the task when the stem goes, so an implicit drop leaves none of them running
    (`a_dropped_stem_stops_its_reprobe_serve_and_peer_serve_tasks`, which also sees a registered `[[serve]]` skill's
    advertisement go after the drop). An aborted re-probe round starts no probe still waiting for a slot after the
    drop; a probe already running is not killed, and ends within its own timeout (see
    [declared activation](declared-activation.md)). A peer-serve request in flight when the stem goes is not
    answered, so its caller's receipt reads `DeliveryUnknown` — the same as at `stop()`.
- **One capability name, one running build** (ER4, R12-01): a stem's provisioner holds each name it serves from the
  reservation on, so a second catalogue line for the name — a new build staged beside the old — waits, deferred
  `capability_already_held`, until the first build goes; one call runs on one build. The stem ticks every 500 ms, so
  the earlier one-round guard let the next tick start the sibling. Per stem: two stems on one node hold names
  separately. No upgrade is built yet — see [demand-driven provisioning](demand-provisioning.md).
- **An install is bounded** (ER4-F1): `[hosts].install_deadline_secs`, an hour when absent, bounds each install;
  one still running at it fails, `deadline`, and frees its name — see
  [demand-driven provisioning](demand-provisioning.md). On the mesh and store paths a stem stages each entry before
  the provisioner installs it, and the staging pull is bounded by its fetcher: the mesh fetcher's timeout, the object
  store client's own, and for the HTTP source 10 s to connect and 30 s per read.
- **One requirement per name on a node** (ER10, R21): a unit with two `[[requirement]]`s of one `ns/name` and different
  filters (two schema editions) is refused at start, by name, before anything is declared — the node publishes one
  `req/` record per name, so the fleet would see one edition only. `wire-check` still reads such a file. Two installs
  of one `tool/{name}` on the node (two stems, or a stopped stem's late install) no longer withdraw each other's
  `tools/{name}/{node}` entry ([§137](../guide/deprecations.md)).
- **One set of `[[serve]]` settings per name:** two sections of one name with different settings are refused at start,
  by name — see [model serving](model-serving.md).
- **Not built:** the catalogue is the supply chain, so `[hosts].trusted_publishers` and their bindings (`[hosts].publisher_namespaces`) are the posture to review; a stem's
  placement is decided at runtime, never by the file; a stem built without `llm` refuses a unit file with a `[[serve]]`.
- **Evidence:** the ledger row
  [every artifact-shaped co-op demo reaches the same outcome as stem nodes](../operations/what-is-proven.md#coop-demos-same-outcome-as-stems).

### Building and starting a stem

The binary needs feature `stem`. `gateway` adds the publish route `POST /gateway/artifacts/publish`;
without it there is no route. With it, the route is mounted only when `[hosts].trusted_publishers`
is non-empty and served only when the node's config sets `http_port`; with `compliance` it admits only
a bearer token holding `artifact:publish` (without it, any valid bearer). `compliance` also lets the
stem's configuration carry a token table, `[oidc]` and `[authority]` — a build without it refuses
each at start — and brings `tls`, so the stem takes `[tls]` and joins an mTLS fleet. `object_store`
reads a library by URL. `llm` is needed for `[[serve]]`: a stem built without it refuses to start
when the unit file has a `[[serve]]` section.

| Flag | Default | Meaning |
|---|---|---|
| `--units <file>` | required | the unit file to declare from |
| `-c, --config <file>` | env overrides on `GossipConfig` defaults | the `GossipConfig` TOML |
| `-p, --port <port>` | from the config | bind port |
| `--host <ip>` | from the config | bind address |
| `-r, --peers <ip:port,…>` | from the config | bootstrap peers |
| `--library <dir \| url>` | none: pull over the mesh (5 s per fetch; a blob past the frame cap in 4 MiB ranges) | read artifact bytes from this directory, or from an object store by URL (`s3://`, `gs://`, `file://`; feature `object_store`, credentials from the environment) |
| `--stage-dir <dir>` | `<placement_root>/stage-<node>` | where a mesh or store pull stages what it fetches, verified, before the runtime reads it; one directory per process — opening it removes an earlier run's half-written parts |
| `--stage-limit-gib <n>` | `256` | the most a stem's stage holds in all; files no line it would install names are removed to make room, and what still does not fit is refused. A librarian's mirror is not limited |
| `--stage-least-kib-per-sec <n>` | `256` | a pull that comes in slower is given up, so that a holder cannot keep a place for ever. Lower it on a site with a slow line |
| `--librarian <manifest>` | off | also take the librarian role over `--library` and this manifest file; needs `--library` and `--publisher` |
| `--manifest-source <url>` | off | with `--librarian`: read the manifest from the store at this URL instead of the file; with a URL `--library`, the librarian also mirrors what the manifest names to its stage |
| `--publisher pair:<hex>` | none | the manifest's publisher key (with `--librarian`) |
| `--tick-ms <n>` | `500` (minimum `50`) | the provisioner's tick |
| `--self-elect <p>` | `0.5` (clamped to `0..1`) | self-election probability per round |
| `--trace-dir <dir>` | off | the **decision trace**: every provisioning decision (what it read, how it ended, the typed reason) recorded from the values the round produced, written as `<dir>/decisions.jsonl` with `decisions.stats.json` (what was dropped) and `coverage.json` (which rules this stem could record) on shutdown; read it with `mycelium explain <dir>/decisions.jsonl --catalogue docs/reference/rule-catalogue.json`. It changes no decision and never waits; the catalogue of what each record means is the [rule catalogue and decision trace](rule-catalogue-and-decision-trace.md) |

## Go deeper

- **Guide:** [tutorial 1, your first stem fleet](../guide/tutorials/01-first-stem-fleet.md) and
  [tutorial 6, declared versus observed](../guide/tutorials/06-declared-versus-observed.md).
- **Runbook:** [capability lifecycle](../operate/capability-lifecycle.md) (declare, check, deploy, publish, watch).
- **Design:** [`plans/design-time-tooling.md`](../plans/design-time-tooling.md) §13.
- **Code:** [`mycelium-wasm-host/src/stem.rs`](../../mycelium-wasm-host/src/stem.rs) and the binary
  [`mycelium-wasm-host/src/bin/mycelium-stem.rs`](../../mycelium-wasm-host/src/bin/mycelium-stem.rs).
