# Shadow acceptance: proposed, shadow, accept

## What it is

An artifact can be published as a proposal. A host loads a proposed entry only into the
[shadow lane](../guide/00-concepts.md#shadow) — as `{ns}/{name}.shadow`, callable by name and never resolved by a
requirer's filter, so it takes no demand — until a reviewer whose key that host lists co-signs it, for the fleet that host is of. Once accepted, the
host withdraws its shadow install, and the entry becomes eligible to load under the real name — which it does only
where demand for that name is unmet. Acceptance does not replace a live provider: while the
[incumbent](../guide/00-concepts.md#incumbent), the version already live under the real name, serves it, the demand
pass records `provider_present` and the floor `floor_met`, and the incumbent keeps serving. This is
how an agent-authored component, or a new version, runs beside real traffic before anything depends on it.

## When to use it, and when not

- **Use it when** a new component or version should be callable and observable on real hosts before a reviewer lets it
  load under the live name — especially one an agent wrote.
- **Not when** you need traffic split or compared automatically: the shadow lane is callable by name, and sending it
  work and judging the result is yours; and not when acceptance should roll a live v1 over to v2 — retiring the
  incumbent is a separate step.

## Turn it on

The publisher marks the description `proposed = true`; each host lists its reviewers.

- `[hosts].trusted_reviewers` ([unit-file § hosts](../reference/unit-file.md#hosts)): reviewer keys whose acceptance
  promotes a proposal; empty means a proposal never loads for real on that host. In code,
  [`require_reviewers`](../../mycelium-wasm-host/src/provisioner.rs), called before the provisioner's first round (after
  it, refused by name and the list unchanged: a change of reviewers is a new `Provisioner` (in process, with an availability gap while it re-installs, or on restart), [deprecations § 238](../guide/deprecations.md#238-a-provisioners-trust-lists-are-fixed-after-its-first-round-2440-sr7)). `mycelium wire-check` reads it the same way: an
  edge only a proposal could fill, where no unit that could host it names a reviewer, is the error
  `unacceptable proposal` ([unit files and wire-check](unit-files-and-wire-check.md), §219).
- `mycelium-artifact accept <library> <ns/name> --key <key-file>` (or `--key-env <VAR>`) co-signs a proposal, **for the
  fleets it names**: the one the key was made for (`keygen --fleet-ca <ca-cert.pem>`), those of `--for <ca-cert.pem>`, or every
  fleet with `--any-fleet`; with none of the three it refuses. And
  `mycelium-artifact verify --reviewer` names a forged or unlisted acceptance (`verify --unit` reads the unit's
  `trusted_reviewers` instead, and names an accepted proposal the unit does not promote), in
  [`mycelium-wasm-host/src/bin/mycelium-artifact.rs`](../../mycelium-wasm-host/src/bin/mycelium-artifact.rs).
- [`is_loadable`](../../mycelium-wasm-host/src/catalog.rs), [`shadow_name`](../../mycelium-wasm-host/src/provisioner.rs)
  and `shadow_namespace` (the namespace a shadow keeps its state in) for code that decides, calls or reads the lane
  itself.
- `a_proposed_entry_loads_only_into_the_shadow_lane_until_a_listed_reviewer_accepts_it`, in
  [`mycelium-wasm-host/src/provisioner.rs`](../../mycelium-wasm-host/src/provisioner.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`provisioning`](../../examples/README.md#the-capability-matrix), whose final wave publishes a proposed v2 beside a live
v1: the proposal runs only in the shadow lane while the incumbent serves the live name, until a reviewer accepts it.
CI runs it.

## What it guarantees, and what it does not

- **Rules:** [`prov.loadable`](../reference/rule-catalogue.md#provloadable) — `accepted` or `not_a_proposal`, refused
  `proposed_unaccepted`; [`prov.promotion`](../reference/rule-catalogue.md#provpromotion) — the shadow install of an entry
  accepted, or no longer in the catalogue, withdrawn (`accepted_withdraw_shadow`), or `still_proposed`. An accepted line that has expired is
  withdrawn from the lane in the same way, and does not install (`line_expired`), so nothing of it runs until it is published and accepted again.
- **An acceptance is for the fleets it names, and no other.** The names are inside the reviewer's signature. In another fleet that
  lists the same reviewer the proposal stays in the shadow lane: traced `acceptance_not_for_this_fleet` under `prov.promotion`,
  warned of once, and counted (`mycelium_artifact_acceptances_for_other_fleets`). A node with no `[tls]` is of no fleet, and only an
  acceptance for any fleet reaches it (`an_acceptance_for_another_fleet_does_not_promote`).
- **An acceptance is of one line, its expiry included.** When the publisher signs the line anew, a reviewer accepts it again. It cannot
  be taken back: a member that kept the accepted line can offer it again until the line expires
  ([keys, fleets and expiry](../operations/artifacts.md#keys-fleets-and-expiry)).
- **One shadow per name** (ER4, R12-01): the shadow lane holds `{name}.shadow` like any name, so two proposals for one
  name load one shadow and the second waits, `capability_already_held`. A shadow never holds the incumbent's name.
- **A shadow keeps its own state** (SR6): a shadow-lane install of `{ns}/{name}` is confined to the namespace
  `{ns}.shadow` — it reads and writes `comp/{node}/{ns}.shadow/…` and emits only under `comp/{ns}.shadow/…`, never the
  incumbent's `comp/{node}/{ns}/…` or `comp/{ns}/…` ([`host.emit_admission`](../reference/rule-catalogue.md#hostemit_admission)
  rev 3). So a shadow is compared on its own state, starting empty; accepting it gives it the incumbent's
  (`a_shadow_cannot_read_or_write_the_incumbents_subtree`, `a_shadow_emits_only_in_its_own_family`; the emit half is
  pinned at the instance's constructor, since no committed fixture emits).
- **A name or a namespace ending `.shadow` is the shadow lane's** (ER4-F2, SR6): a catalogue line providing `x.shadow`,
  or any capability in a namespace `….shadow`, is refused at load (`InstallableCatalog::from_kv`;
  `mycelium_artifact_catalog_lines_refused_total{reason="shadow_name"}` or `{reason="shadow_namespace"}`) and, in a
  catalogue built in code, by `provision_round` (`prov.demand_response` rev 5 and `prov.presence_floor` rev 6,
  `reserved_name`), so it never holds the name a proposal of `x` is shadowed under nor shares a shadow's state
  (`a_catalogue_line_named_for_the_shadow_lane_is_refused_by_name`, `a_catalogue_line_in_a_shadow_namespace_is_refused`).
  `mycelium-artifact publish` and the gateway's publish route refuse it by the same names, `shadow_name` and `shadow_namespace`.
- **Not built:** acceptance is per host — a host with a different reviewer list decides differently; reviewers are a
  separate key set from publishers, so the review is only as strong as who holds those keys; an accepted entry's fuel
  is still its signer's ([guide 16 § Agent-authored functions](../guide/16-guardrails.md#agent-authored-functions-the-legitimate-uses-of-dynamic-load)).
- **Evidence:** the ledger row
  [a looping entry is stopped at its fuel budget, and a proposed entry loads only into the shadow lane](../operations/what-is-proven.md#looping-entry-stopped-at-fuel-budget).

## Go deeper

- **Guide:** [16 § Agent-authored functions](../guide/16-guardrails.md#agent-authored-functions-the-legitimate-uses-of-dynamic-load).
- **Runbook:** [artifacts § Trust and provenance](../operations/artifacts.md#trust--provenance).
- **Design:** decision D20 in [`plans/design-time-tooling.md`](../plans/design-time-tooling.md).
- **Code:** `is_loadable` in [`mycelium-wasm-host/src/catalog.rs`](../../mycelium-wasm-host/src/catalog.rs) and the
  promotion in `provision_round`, [`mycelium-wasm-host/src/provisioner.rs`](../../mycelium-wasm-host/src/provisioner.rs).
