# Unit files and wire-check

## What it is

A [unit file](../guide/00-concepts.md#unit-file) is one TOML file per deployable unit, declaring what it offers, needs,
groups and hosts, its [lanes](../guide/00-concepts.md#lane), the authority it expects and the rules it carries. One loader
reads it for five consumers: `mycelium wire-check`, the stem, an SDK agent's `POST /gateway/units/declare`,
`mycelium declare` and `mycelium test --faults`.
[`wire-check`](../guide/00-concepts.md#wire-check) is a pure function over a directory of unit files that applies the
mesh's own match rule and names, by kind, everything that could not bind — so a deployment is checked before anything
runs. Its answer is *would bind*, never *is bound*; the runtime keeps the last word, and a
[wiring report](../guide/00-concepts.md#wiring-report) set beside an observation shows the difference.

## When to use it, and when not

- **Use it when** a fleet's units are written down and you want an unwired requirement, a schema mismatch or an
  unauthorisable edge found in CI rather than in production.
- **Not when** you need to know what is bound now: the check never observes a fleet. `[[lane]]` and `[[mandate]]`
  are read only by the check; `[[rule]]` is read by the check and, at run time, by a node with an
  [`[authority]`](declared-authority.md) table, which builds its evaluator from its own unit's rules — a stem
  without one logs them and an SDK agent reports them in `not_enforced`
  ([unit-file § Who reads which section](../reference/unit-file.md#who-reads-which-section)).

## Turn it on

This feature is turned on in code: the check is in the `mycelium` binary, and a file loads with
[`NodeCapabilityConfig::load_from_file`](../../src/capability_config.rs). Every example's declaration directory under `examples/units/` —
[`provisioning/provider-a.toml`](../../examples/units/provisioning/provider-a.toml) among them — is checked by CI with
`scripts/wire-check-examples.sh`.

- `mycelium wire-check <units-dir> [--library <dir>] [--schemas <dir>] [--format text|json|dot] [--strict-deployed]
  [--no-authority]` — a file that does not load exits 2 naming the field
  ([capability lifecycle § Check](../operate/declaring-a-fleet.md#check-them-together)); an option
  given without its value (a trailing `--library`, `--schemas`, `--revision` or `--format`) exits 2 naming it rather
  than checking without it ([deprecations § 172](../guide/deprecations.md#172-an-option-that-takes-a-value-and-has-none-is-a-usage-error-2410-engineering-review-er47)).
  `--format dot` names each node by its kind and name (`unit:`, `group:`, `artifact:`, `lane:`, one `unbound:…` per
  requirement that could not bind), so no two collide, and escapes every string
  ([§ 173](../guide/deprecations.md#173-wire-checks-dot-node-ids-name-their-kind-and-mycelium-rules-links-only-to-rules-it-holds-2410-engineering-review-er47);
  `the_dot_export_keeps_every_node_apart_and_every_string_quoted`).
- Sections: `[[lane]]` ([unit-file § lane](../reference/unit-file.md#lane)), `[[mandate]]`
  ([unit-file § mandate](../reference/unit-file.md#mandate)) and `[[rule]]` ([unit-file § rule](../reference/unit-file.md#rule)),
  beside the offers, needs and hosting sections other pages own.
- The JSON output's schema is [`declaration.schema.json`](../reference/declaration.schema.json).
- In code, [`check`](../../src/wire_check.rs).
- `every_error_class_is_reported_by_name`, in [`src/wire_check.rs`](../../src/wire_check.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`compare_stem_observations`](../../examples/README.md#the-capability-matrix): [`first_stem_fleet`](../../examples/README.md#the-capability-matrix)'s exported
wire-check report beside one observer's snapshot of who provides `demo/echo` — what would bind against what did. CI
runs it, and the [sixth tutorial](../guide/tutorials/06-declared-versus-observed.md) walks it.

## What it guarantees, and what it does not

- No guarantee or rule id of its own: the check applies [`cap.match`](../reference/rule-catalogue.md#capmatch), the same
  rule the resolver uses.
- **An edge to a hosted component is read as the provider built from the declaration decides a member's call of
  it** (2026-11-18;
  [ledger](../operations/what-is-proven.md#wire-check-reads-a-hosted-edge-as-its-provider-decides)). Where the
  edge's provider is a `wasm-component` artifact, the overlay reads the rules of each unit that could host it —
  the ones a node with [`[authority]`](declared-authority.md) loads — on the shape that provider decides
  (`cap.invoke` on `cap:{ns}/{name}`; `tools/call` on `tool:{name}` in the `tool` namespace), for the calling
  **node**, field by field and in order ([deprecations §108, §122](../guide/deprecations.md)). A rule for `"*"` or
  `node:<ip>:<port>` in every host passes the edge; `node-decided edge` and `mandate-dependent edge`
  are errors of their own kind (a provider built from `[authority]` refuses the call), `host-dependent edge` is a
  warning; anything else is `unauthorisable edge`, naming the
  reason. The co-op fixture's `depot-a.toml` over `route-optimizer.toml` is the worked case, and each reading is
  tested beside the provider's decision.
- **Not built, each an open ledger row:** an edge to a **deployed** provider is read for the requirer's unit
  principal from any unit's rules, which is not how its provider decides it
  ([row](../operations/what-is-proven.md#wire-check-reads-a-deployed-edge-for-the-unit)); a component a unit
  declares as a plain `[[capability]]`, and a `blob`-provided capability, are read that way too
  ([row](../operations/what-is-proven.md#wire-check-does-not-know-a-declared-capability-is-hosted)). A provider that
  decides on the calling unit's principal is not built (identity-and-lifecycle §9, O9).
- **A file the check reads that a node refuses to declare** (ER10, R21; [§137](../guide/deprecations.md)): two
  `[[requirement]]`s of one `ns/name` with different filters. The check reads each filter on its own; a stem and
  `units/declare` refuse the unit by name, since a node publishes one requirement record per name.
- **Not known to the check, by design:** placement — `[hosts]` describes eligibility and the check never says which
  host installs, nor which node a `node:` rule's caller is; an observed binding — the answer is *would bind* and
  *could admit*.
- **Two readings decided in review** (ER34, decision D11; [§218](../guide/deprecations.md)): a `type-cross constraint`
  is a warning, naming the artifact, when an artifact a unit could host matches the filter — the edge binds by
  provisioning; a proposed artifact only where a host names a reviewer — and an error otherwise; a `presence
  unhostable` floor counts every unit whose `[hosts]` could take a matching artifact (a proposed one only where the unit
  names a `trusted_reviewers` key), whether or not it declares the band (plan D17, kept), though at run time only a stem that declares a band fills it — the finding names the counted
  hosts that do not, and a floor met only by counting them is the warning `presence met by undeclared hosts`
  (`a_type_cross_a_hostable_artifact_satisfies_is_a_warning`,
  `the_presence_floor_counts_hosts_that_do_not_declare_the_band`).
- **A proposal binds only where a host would accept it** (ER37's follow-up, [§219](../guide/deprecations.md)): one
  rule for the type-cross, the resolver and the presence floor — a proposed artifact counts on a unit that could host
  it only when that unit names a `trusted_reviewers` key, since elsewhere a proposal never loads for real (D20). An
  edge only such a proposal could fill is the error `unacceptable proposal` beside `unwired requirement`, as an edge
  nothing can fill is; `would bind after acceptance` names only the reviewing hosts, and a presence floor names a
  proposal it left out. An artifact that cannot bind — `unacceptable proposal` or `unhostable entry` — is reported only
  when nothing binds the edge; beside one that does it says nothing, as beside a deployed provider
  (`a_proposal_no_host_can_accept_binds_no_edge`, `a_proposal_no_host_can_accept_fills_no_presence_floor`,
  `an_artifact_that_cannot_bind_is_silent_beside_one_that_binds`).
- **The loader refuses what a reader would ignore** (ER37): an unknown key in **every section** — already the top
  level, `[[activation]]` and its tables (#636), `[[mandate]]`, `[[rule]]` and `[[schedule]]`; since §218 a
  `[[serve]]`, a `while_live`, a `[[group.provides]]` and anywhere in an artifact description; since
  [§219](../guide/deprecations.md) `[hosts]`, `[[presence]]`, `[[capability]]`, `[[requirement]]`, `[[group]]` with
  its `filter`, `requires` and `topology_policy`, `[schedule.holders]`, every `ranking` table and `[[lane]]` — and a
  `schema_id` or `attrs` in a `while_live` (`keys_and_qualifiers_the_stem_ignores_are_refused`,
  `an_artifact_description_refuses_an_unknown_key`, and one `*_refuses_an_unknown_key` test per section in
  `src/capability_config.rs`). In `[hosts]` and `[[presence]]` an ignored key was fail-open: a misspelt
  `install_budget_bytes`, `fuel_per_call` or `max_providers` loaded as no bound. An unknown key in a mesh manifest's
  `[[group.capability]]` still loads (`manifest/current` is a KV record any node version may have written), and so
  does one in a node configuration's `[topology_policies.<group>]` — the node configuration's unknown-key policy is not
  changed here (*not built*). This is the page for those refusals; [model
  serving](model-serving.md)'s `while_live` line stays true (it names `ns` and `name`).
- **A key that is not a key is refused at load** ([upgrade note](../guide/deprecations.md#252-a-hosts-key-that-is-not-an-ed25519-key-is-refused-at-load-by-every-reader-2450-1086),
  #1086): every entry of `[hosts]`' `trusted_publishers`, `operator_publishers` and `trusted_reviewers`, and every
  `publisher_namespaces` key ([unit-file § hosts](../reference/unit-file.md#hosts)), is `pair:<64 hex>`, a key's id as `mycelium-artifact keygen` prints it — the
  lower-case prefix, no white space, 64 hex digits — or the unit is refused naming the field, in the stem's words. Before,
  wire-check read `trusted_publishers = ["pair:coop-ci"]` beside an identical binding as a host, and a stem refused
  the same file at start; now wire-check, `test --faults`, `mycelium declare`, `units/declare` (400 `invalid unit file`)
  and the stem read it one way. An operator key is compared with the trusted keys as a key, so two spellings of one key
  load; and wire-check counts no placeholder host or reviewer even in a `Unit` built in code and never validated
  (`a_hosts_key_that_is_not_an_ed25519_key_is_refused_by_name`,
  `an_operator_key_spelled_in_the_other_case_is_the_trusted_key`, `the_load_time_key_parser_agrees_with_publisher_key_parse`,
  `a_placeholder_key_in_an_unvalidated_unit_hosts_and_accepts_nothing`,
  `the_coop_fixture_with_placeholder_keys_is_refused_by_the_loader`).
- **Who enforces a `[[rule]]` at run time:** a node whose configuration has an `[authority]` table builds its
  evaluator from its own unit's `[[rule]]`s ([declared authority](declared-authority.md)); a stem without one logs
  them, and an SDK agent reports them in `not_enforced`. `[[mandate]]` is read by the check only.
- **Evidence:** the ledger row
  [the declared fleet checks offline and runs as stem nodes](../operations/what-is-proven.md#declared-fleet-checks-offline-runs-stem).

### Findings, flags and exit codes

| Kind | Severity |
|---|---|
| `unwired requirement` — no declared capability satisfies the filter | error |
| `schema-only mismatch` — it matches except for `schema_id` | error |
| `type-cross constraint` — a constraint's value type can never compare with the offered attribute | error; a warning when an artifact a unit could host matches the filter (a proposed one only where a host names a reviewer) |
| `empty group` — nothing satisfies the group's filter | error |
| `unknown schema` — a `schema_id` the schema directory does not define (only with `--schemas`) | error |
| `group requires unmet` — a group's `requires` binds to nothing | error |
| `orphan lane` — consumed and never produced, or the reverse | error |
| `unhostable entry` — an artifact would satisfy the filter but no `[hosts]` can take it, and nothing else binds the edge. A host can take it only if its kind and budget fit **and** a trusted key is bound to the artifact's namespace or `ns/name` in `publisher_namespaces`, or it accepts unsigned entries. A description names no signer, so a host counts when **any** trusted key is bound there; a line signed by a key bound nowhere, or elsewhere, is still refused at run time (`namespace_not_bound`). | error |
| `unacceptable proposal` — a **proposed** artifact would satisfy the filter, but no unit that could host it names a `trusted_reviewers` key, so it never loads for real; reported only when nothing else binds the edge | error |
| `presence unhostable` — a `[[presence]]` floor cannot be met (it counts every unit that could host a matching artifact — a proposed one only where the unit names a reviewer; the finding names those that do not declare the band, which do not fill it at run time) | error |
| `presence met by undeclared hosts` — a `[[presence]]` floor is met only by counting hosts that do not declare the band | warning |
| `presence bands overlap` — two `[[presence]]` bands, at least one capped, can match the same providers | warning |
| `unauthorisable edge` — no declared rule and mandate could admit the call; for a hosted component, no rule of a unit that could host it admits a calling node | error |
| `would bind by provisioning` — no deployed provider, but a hostable artifact matches | warning; error with `--strict-deployed` |
| `would bind after acceptance` — as above, but the artifact is **proposed** and loads only into a shadow lane until accepted, on the hosts that name a `trusted_reviewers` key | warning; error with `--strict-deployed` |
| `ungoverned edge` — the requirer declares no mandate and no rule while other units do | warning |
| `node-decided edge` — an edge to a hosted component is admitted only by a rule or mandate naming the requirer's unit principal, where its provider decides the calling node (`node:{sender}`): a provider built from `[authority]` refuses the call | error |
| `host-dependent edge` — of the units that could host a component, one's own rules admit the call and another's do not | warning |
| `mandate-dependent edge` — the rule that would admit a hosted edge requires a mandate scope; a provider built from `[authority]` entitles no authority to one, and refuses | error |
| `unranked ranking` — a ranking on an attribute no matching capability carries | warning |
| `single provider` — exactly one possible provider | warning |

Flags (`mycelium wire-check <units-dir> --help`):

| Flag | Effect |
|---|---|
| `--library <dir>` | read every `*.toml` in `<dir>` as an artifact description |
| `--schemas <dir>` | the [schema](../develop/logs-and-schemas.md#publish-a-schema) directory; every declared `schema_id` must name a `.json` file in it |
| `--format text\|json\|dot` | text (default), the versioned JSON declaration document, or a Graphviz picture |
| `--strict-deployed` | the two *would bind* warnings become errors |
| `--no-authority` | skip the authority overlay (`unauthorisable edge`, `ungoverned edge`, `node-decided edge`, `host-dependent edge`, `mandate-dependent edge`, `unissuable grant`) |
| `--revision <rev>` | the revision stamped on the JSON; defaults to `git rev-parse HEAD` in the units directory |

Exit codes: **0** no errors, **1** at least one error, **2** a usage error or a file that does not
load. The JSON output's schema is [`docs/reference/declaration.schema.json`](../reference/declaration.schema.json)
(`$id` `mycelium.design/declaration/1`); a field removed, renamed or made required is a new schema version, a
field added is optional and keeps it. Put the check
in CI beside the schema gate: a red check stops a merge.

## Go deeper

- **Guide:** [tutorial 2, code to declarations](../operate/declaring-a-fleet.md) and
  [20 § Checking authority before deployment](../guide/20-authorising-actions.md#checking-authority-before-deployment-the-wire-check-overlay).
- **Runbook:** [capability lifecycle](../operate/capability-lifecycle.md) (declare, check, deploy).
- **Design:** [`plans/design-time-tooling.md`](../plans/design-time-tooling.md).
- **Code:** [`src/wire_check.rs`](../../src/wire_check.rs) and [`src/capability_config.rs`](../../src/capability_config.rs);
  the reference is [`unit-file.md`](../reference/unit-file.md).
