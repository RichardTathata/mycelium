# Presence bands: floors and ceilings

## What it is

A [presence band](../guide/00-concepts.md#presence) keeps a capability live across the fleet whether or not anyone is
asking for it: at least `min_providers` (the floor) and, if declared, at most `max_providers` (the ceiling). Each stem
that declares the band in its own unit file supervises it; the band is not published to the fleet, so a host that does
not declare it does not fill it. Below the floor, hosts self-elect to install the cheapest loadable entry that passes provenance and eligibility. Above the
ceiling, the hosts ranked beyond it by the band's rendezvous order withdraw — every host with the same view agrees
which — among the providers that advertise they will shed. The band is a target the fleet converges to, not a count it
guarantees at every moment.

## When to use it, and when not

- **Use it when** a capability must be there before the first request — a router, a safety check, a model the first
  caller should not wait for — and should not grow without bound.
- **Not when** you want providers only while there is demand: that is [demand-driven provisioning](demand-provisioning.md).
  Avoid overlapping bands with tight ceilings over one capability: they can trade a provider back and forth.

## Turn it on

Declare the band in each stem's unit file; a stem refuses `[[presence]]` without `[hosts]`. `mycelium wire-check`'s
`presence unhostable` counts every unit that could host a matching artifact toward the floor, declaring or not (plan
D17, kept by D11) — for a proposed artifact only a unit that names a `trusted_reviewers` key, the one place it would
load for real (ER37's follow-up, §219) — and names the counted hosts that do not declare the band (ER34); a floor met
only by counting them is the warning `presence met by undeclared hosts`. The catalog demo's
[`examples/units/catalog/late.toml`](../../examples/units/catalog/late.toml), which CI's wire-check reads, declares a
floor.

- `[[presence]]` ([unit-file § presence](../reference/unit-file.md#presence)): the filter inline (`ns`, `name`,
  `schema_id`, `attrs`, `ranking`), `min_providers` (`0` is refused) and an optional `max_providers` (refused below the
  floor). Any other key is refused by name (§219) — a misspelt `max_providers` used to load as no ceiling.
- In code, [`supervise`](../../mycelium-wasm-host/src/provisioner.rs) and
  [`supervise_band`](../../mycelium-wasm-host/src/provisioner.rs) on the provisioner.
- A stem advertises `prov-shed/{ns}:{name}:{hash}` for each band it supervises with a ceiling; a provider that does not
  (registered in code, or a stem without this band) keeps its place once seen unmarked for two advertise intervals.
- `exactly_the_surplus_above_a_ceiling_withdraws`, in
  [`mycelium-wasm-host/src/provisioner.rs`](../../mycelium-wasm-host/src/provisioner.rs), checks the ceiling's ranking
  alone — the shed view, for every band size and ceiling, withdraws exactly the surplus — not a running band.

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`first_stem_fleet`](../../examples/README.md#the-capability-matrix): three hosts keep a floor of two providers of a
signed echo component and settle under the ceiling they declare; CI runs it. That a floor is filled and re-filled when a
provider goes is `the_stem_fleet_fills_a_presence_floor_and_reheals`, in
[`mycelium-wasm-host/src/stem.rs`](../../mycelium-wasm-host/src/stem.rs).

## What it guarantees, and what it does not

- **Rules:** [`prov.presence_floor`](../reference/rule-catalogue.md#provpresence_floor) — `below_floor` starts an install
  here, `floor_met`, deferred `self_election_declined` or `capability_already_held`, or refused `already_hosted`,
  `artifact_hosted_as`, `provenance_rejected`, `ineligible`, `no_loadable_candidate`, `rights_refused` or
  `reserved_name` (a floor on a name ending `.shadow`, the [shadow lane's](shadow-acceptance.md)), rev 5 (rev 4 could
  install a line named for the shadow lane; rev 3 let the floor start a second build of a name this host already held;
  earlier revisions chose the cheapest line before
  checking it, so a cheaper line any member gossiped stalled the floor); [`prov.shed`](../reference/rule-catalogue.md#provshed) — `above_ceiling` withdraws the
  hosts ranked beyond it, rev 2 (rev 1 drew per host, and every host could withdraw at once).
- **Not built:** a cardinality guarantee — a count sits outside the band while installs and withdrawals settle, and a
  wrong view of the providers costs at most its own wrong entries; a fleet-wide band — each host fills only the bands
  it declares; placement — which host fills a gap is the self-election's roll; feeding an install's failure back into
  the choice — a trusted line whose install always fails is chosen again every round, and the floor is not filled here.
  A line naming an artifact this host already hosts as another capability (signed by a trusted publisher, or any
  member's line on a host with `accept_unsigned = true`) no longer holds the floor at `already_hosted` (ER4, D4b): it is
  dropped and another digest for the name is tried, and when none is left the floor is refused `artifact_hosted_as`;
  serving one placed file under two names is not built.
- **One build per name** (ER4, R12-01): a name this host already holds — reserved or live, started by the floor or
  by demand — answers the floor here (`already_hosted` when the holder is one of the floor's candidates,
  `capability_already_held` when it is another line, rev 4), so the floor never starts a second build beside it. The
  holder need not match the floor's attributes: a held name still answers it.
- **Evidence:** the ledger row
  [every artifact-shaped co-op demo reaches the same outcome as stem nodes](../operations/what-is-proven.md#coop-demos-same-outcome-as-stems).

### Which host withdraws above a ceiling

Above a band's `max_providers`
([`[[presence]]`](../reference/unit-file.md)), the hosts ranked beyond `max` by the band's rendezvous order
withdraw (`mycelium::election::rank`, rule `prov.shed` rev 2) — every host with the same view agrees
which, so exactly the surplus leaves. Only providers that will act are ranked: a stem advertises a `prov-shed/{ns}:{name}:{hash}` capability
for each band it supervises with a ceiling (visible under `GET /gateway/kv/keys?prefix=cap/`); a provider that
does not — registered in code, a stem without the band — keeps its place once seen unmarked for two advertise
intervals. What to expect and do:

- **Bound.** A view with *k* wrong entries (a crashed provider still advertised, a mark not yet arrived) can
  leave the band at `max − k` for a round, and it never cascades. The floor refills only below `min`: between
  `min` and `max` the band stays where the round left it until demand or a new install moves it. A stem drops its
  `prov-shed` mark while it serves the band without an install it could withdraw (`marks_band`), so it then
  counts as fixed.
- **See a wrong departure:** when a band that was above its ceiling falls below it and the providers that left
  had no `prov-shed` mark (and had been unmarked for two advertise intervals), a stem counts `mycelium_artifact_presence_unranked_departures_total` and logs a
  warning naming the band and the providers (a crash, or a stem that withdrew in rank
  before its mark reached this node, within the *Bound* above; the two look the same from here). Each
  stem counts what **it** saw, and only when its last round above the ceiling was within 20 s (four advertise
  intervals) of the dip: a stem whose rounds are further apart (a long `--tick-ms`, a stalled round) counts nothing,
  so read the counter per stem and correlate by band, provider and time.
- **Overlapping bands** (say one unattributed, one attribute-restricted, over the same capability, at least one with
  a ceiling) can trade a provider back and forth — the capped one sheds against its ceiling while the other's floor
  or ceiling brings one back. `mycelium wire-check` names the pair (`presence bands overlap`, a warning) unless they
  are disjoint (an `eq` on one attribute to different values, or different `schema_id`s), are one band however
  spelled, or are a floor and a ceiling over one population with the floor at or below the ceiling; give them
  room, drop a ceiling, or make the filters disjoint.
- **Seeing who withdrew.** `mycelium_artifact_presence_sheds_total` counts this node's withdrawals; for the band
  and the rank, run the stem with `--trace-dir` and read the `prov.shed` decisions with `mycelium explain`
  ([reading a trace](rule-catalogue-and-decision-trace.md)): `above_ceiling` is a withdrawal,
  `ranked_within_ceiling` a host that stayed, with its rank in the inputs. **The stem writes the trace when it
  shuts down**, on SIGINT or SIGTERM.
- **A runnable ceiling.** `cargo run -p mycelium-wasm-host --example first_stem_fleet` (run in CI) declares a
  band of exactly two over three stems that all self-elect; the run settles to two, the surplus host withdrawing
  by rank.

## Go deeper

- **Guide:** [tutorial 1, your first stem fleet](../guide/tutorials/01-first-stem-fleet.md).
- **Runbook:** [capability lifecycle](../operate/capability-lifecycle.md).
- **Design:** [`design/artifact-library.md`](../design/artifact-library.md) and plan D17 in
  [`plans/design-time-tooling.md`](../plans/design-time-tooling.md).
- **Code:** `provision_round` and the supervision policy in
  [`mycelium-wasm-host/src/provisioner.rs`](../../mycelium-wasm-host/src/provisioner.rs).
