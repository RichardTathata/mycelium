# Intents

## What it is

An [intent](../guide/00-concepts.md#intent) is desired state published as soft state, not a command: a membership band
for a group, a tuning value for a parameter, a timing set. It is written under `sys/govern/`, stamped when written, and
gossiped like any key. Each node's governor reads it, decides locally how to reconcile, and applies it to itself; an
intent can name one node, and then only that node applies it. An intent evaporates: a governor stops acting on one
whose writer has not refreshed it within its window, so management that vanishes leaves the fleet holding its last
intent for a while and then its own defaults, never a stuck command. A node's local pin wins over a fleet intent.

## When to use it, and when not

- **Use it when** an operator or an agent wants to steer the fleet — size a pool, retune a parameter — without a
  control plane that the fleet would depend on.
- **Not when** the change must take effect on every node at once or be acknowledged: an intent is reconciled per node,
  as each one sees it and as its governor's spacing allows.

## Turn it on

This feature is turned on in code; the governor that reads each intent must run on the nodes that should apply it.

- [`publish_membership_intent`](../../src/agent/membership_governor.rs): a group's band
  ([governed membership](governed-membership.md)).
- [`publish_tuning_intent`](../../src/agent/tuning_governor.rs): a value for a parameter a node has not pinned.
- [`govern_timing`](../../src/agent/introspect.rs)`(health_check_interval_secs, reconnect_backoff_secs, target)`, which
  publishes a [`TimingIntent`](../../src/agent/timing_governor.rs): a node's timing set in one pass; it refuses an
  intent that would govern nothing.
- Over HTTP, `POST /gateway/govern/membership`, `/govern/tuning` and `/govern/timing`, under `govern:write` — a scope
  checked only in a build with `compliance` (the published node has it); without it any valid bearer writes an intent.
- [`FleetIntent`](../../src/agent/intent.rs): the shared transport — publish, freshness and evaporation, node
  targeting — that each governor's own policy sits on.
- `test_governor_node_targeted_intent`, in [`src/lib_tests.rs`](../../src/lib_tests.rs): a node-targeted intent is
  applied by the named node and not by the publisher's.

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`elastic_intent`](../../examples/README.md#the-capability-matrix): an operator publishes a band for `rush-pool`, goes
offline, and the band still holds. CI runs it. [`diagnostics`](../../examples/README.md#the-capability-matrix) shows a
node naming an intent-versus-reality mismatch from its own view.

## What it guarantees, and what it does not

- No guarantee or rule id of its own: what an intent leads to is its governor's decision, such as
  [`membership.governed`](../reference/rule-catalogue.md#membershipgoverned); under which control profile a governor
  enforces is [adaptive stability](adaptive-stability.md)'s.
- **Not built:** an intent is not authenticated beyond the KV write that carried it, and the governance routes are
  where authority is checked (`govern:write`, audited under `compliance`); nodes can disagree while it gossips; an
  intent whose writer disappears stops binding after its window, by design.
- **Evidence:** the [what-is-proven](../operations/what-is-proven.md) ledger has no row for intents on their own.

### Automatic tuning, and how to bound it

For self-tuning, call `GossipAgent::start_cluster_tuner(interval, policy)` — a decentralized,
coordinator-free advisor: each node observes the live peer count, recomputes the M8 formula, and
gossips a recommendation to `sys/config/{param}`; every node applies it **only if its local
`ConfigPolicy` accepts it** (`accept_all()` / `reject_all()` / `clamped(min, max)`, or your own
closure). `start_config_applier(policy)` opts a node into applying without advising. The advisor
*advises*; the node *decides*.

Both of the next bind the automatic tuner only; a value set by hand with `set_*` is the operator's own.

- **Local (sovereign).** On a node: `set_dynamic_tuning(bool)` (master enable/disable),
  `lock_tuning_floor(param, v)` / `lock_tuning_ceiling(param, v)` (low/high watermark),
  `set_tuning_ratchet(param, Ratchet::Up|Down|Off)` (one-way: `Up` never auto-decreases,
  `Down` never auto-increases), `clear_tuning_locks(param)` / `clear_all_tuning_locks()`.
  Inspect with `tuning_governor()`. `param` is a `HotParam` (`InboundFps` / `WriterDepth` /
  `BulkHandlers`).
- **Fleet (advisory, evaporating).** Any entity with a concern (human via gateway, or an agent)
  calls `publish_tuning_intent(GovernIntent)` → gossiped to `sys/govern/fleet`. Nodes running
  `start_governor_reconciler()` apply it **only where they have not locally pinned the param**
  (local always wins) and **only while it is fresh** — re-publish within `GOVERN_INTENT_TTL_MS`
  (5 min) or it evaporates and the node self-heals to its own derivation. Nothing is ever
  permanently locked: a lock/ratchet is just the currently-winning intent, lifted by a newer one.
  A newer intent **replaces** the older: a param it does not name returns to unconstrained and a
  master switch it leaves unset returns to on, as if the old intent had evaporated. The timing intent (`sys/govern/timing`) is the same — a
  field it leaves at `0`, or sets outside the bound, is the node's own value again.

### The routes of an operator

The fleet-intent surface is also exposed over the gateway, so a HITL operator (or an
external agent) governs without a Rust dependency. HTTP is **opt-in per node** (the
`gateway` feature); headless nodes still reconcile and self-heal — they just are not an
operator entry point. Publishing is an idempotent LWW KV write, so **any** gateway node
accepts the POST and it gossips to converge — no elected/active endpoint, no forwarding
(want one URL? put an operator-side load balancer in front of the gateway nodes).

| Route | Scope | Body / effect |
|---|---|---|
| `POST /gateway/govern/tuning` | `govern:write` | `{"enabled":bool?, "params":[{"param","floor"?,"ceiling"?,"ratchet":"up\|down\|off"}], "target":NodeId?}` → publishes a `GovernIntent` to `sys/govern/fleet`. **400** for an unknown field (top level or in a directive), a non-boolean `enabled`, a non-integer `floor`/`ceiling`, or a `target` that is not a node-id string |
| `POST /gateway/govern/timing` | `govern:write` | `{"health_check_interval_secs"?, "reconnect_backoff_secs"?, "target":NodeId?}` (`0`/absent = leave that setting as it is — a value an earlier intent applied stays while any fresh intent stands, and reverts only when none does) → publishes a `TimingIntent`; a node that pinned its timing locally ignores it. Refused **400**: a value above 3600 / 300, a field that is not a non-negative integer, a body that is not an object or names an unknown field, an intent that governs neither setting, and a `target` that is not a node id (it was read as *no target* — the whole fleet). To release governance, stop publishing: an intent lapses after its 30 s lease. The KV doors (`/gateway/kv`, `/gateway/kv/quorum`, `/gateway/overlay/consistent/set`) refuse every key in a namespace the substrate or a companion owns **403** `protected_key`, the topology override included — it has its own route below — an intent goes through its `govern:write` route. **Not claimed:** a peer writing `sys/govern/…` through Layer I is accepted (detection, not prevention), and the intent's `written_at_ms` is the writer's — a future stamp keeps it fresh until a newer intent replaces it |
| `POST /gateway/govern/membership` | `govern:write` | `{"group", "min", "max"?, "drain":[NodeId]?, "target":NodeId?}` → publishes a `MembershipIntent` to `sys/govern/membership/{group}`. **400** for a missing or non-integer `min`, a non-integer `max`, an unknown field, or a `target` that is not a node-id string |
| `POST /gateway/govern/topology-override` | `govern:write` | `{"group", "override": bool}` → `true` writes `sys/topology-override/{group}` = `true`, relaxing the group's Hard topology gate; `false` tombstones it. Audited in a `compliance` build with `[tls]` configured. **400** for a missing or `/`-bearing group, a non-boolean `override`, or an unknown field Read which overrides are engaged from `topology_overrides` on `GET /gateway/govern` (`govern:read`) — the raw KV routes refuse `sys/`. The record is unsigned and any admitted member can write or tombstone it; the list reports it as the gate reads it |
| `POST`/`DELETE /gateway/govern/group` | `govern:write` | `{"group"}` (POST) / `?group=G` (DELETE) → **this node** joins or leaves `group`. The route for a **governed** group — one under a live membership intent — whose members decide its elections; `POST`/`DELETE /gateway/mesh/group` (`mesh:write`) refuses such a group **403** `governed_group`. Works for any group; audited. A `DELETE` refuses any parameter but `group` (a `target` is not dropped and applied here). The group stays governed while its intent is re-published within 5 min; `POST /gateway/units/declare` refuses a governed group's `[[group]]` |
| `POST /gateway/govern/profile` | `govern:write` | `{"profile": "legacy"\|"observe"\|"enforce-local"\|"enforce-allocated"}` → steps **this** node's control profile ([stability and control](../operate/stability-and-control.md)); an unknown name is **400**, as is a non-object body or any other field (`target` included). Audited like the others |
| `GET /gateway/govern` | `govern:read` | this node's **effective** tuning-governor snapshot (reconciled local pins + fleet intent) |

- **Per-node control without per-node HTTP:** set `target: <NodeId>` on a tuning, timing or membership intent and POST
  it to *any* gateway node — it gossips to everyone (including headless nodes) and only the
  named node applies it (with local veto). Never reach a node's own HTTP for this. (`/govern/profile`
  takes no `target` — it refuses one, 400 — and steps the node that answers.)
- **Scopes are deny-by-default** (`compliance`): `govern:read` / `govern:write` must be granted
  via `gateway_scoped_tokens` (or OIDC group mapping); an unmapped token is 401, an
  insufficient one 403.
- **Provenance:** in a `compliance` build with `[tls]` configured, every governance POST — tuning, timing,
  membership, profile, topology-override, `POST`/`DELETE /gateway/govern/group`, and `POST /gateway/identity/revoke` — is sealed into the
  tamper-evident audit trail (`action = Admin`, principal `gateway/govern`), queryable + verifiable at
  `GET /gateway/audit`. One that leaves no record — no `compliance`, or no `[tls]` identity to seal with (warned) —
  is counted: `/stats` `governance_unaudited` beside `governance_changes`. Alert on it where the audit
  trail is a control.
- **Observability:** per-node Prometheus gauges (`mycelium_governor_auto_enabled`,
  `mycelium_governor_{floor,ceiling,ratchet,locally_pinned}{param=…}`) report **effective**
  state on `/metrics` (`metrics` feature; ceiling `-1` = unbounded, floor `0` = no floor). The
  operator aggregates the fleet view in their own Prometheus/Grafana — *library, not platform*.
  Prometheus carries effective state only; intent history lives in KV + the audit trail.

## Go deeper

- **Guide:** [keep the fleet from overreacting](../operate/stability-and-control.md);
  [the management-as-intent wiki page](../wiki/domain/theory/management-as-intent.md).
- **Runbook:** [control profiles](../operate/stability-and-control.md) and [diagnosing](../operate/diagnosing.md).
- **Design:** [`plans/elastic-sizing-intent-governed.md`](../plans/elastic-sizing-intent-governed.md).
- **Code:** [`src/agent/intent.rs`](../../src/agent/intent.rs) and the three governors beside it.
