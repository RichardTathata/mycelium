# Declare

## What it is

`mycelium declare [project-dir] [--watch]` sends a project's declaration to a gateway and, under `--watch`, keeps it
current as the files change — the [declaration watch](../guide/00-concepts.md#declaration-watch). The project's
`units/*.toml` go through `POST /gateway/units/declare`, each unit's previous handle retracted once the new text is
declared, so a renamed capability does not linger and a good edit shows no gap; its `skills/<ns>/<name>.md` become
prompt templates through the route that owns `prompts/`. Every tick runs the same `wire-check` the subcommand runs first: a finding leaves the last good
declaration standing and says so. Nothing is restarted — the loop is over data the node accepts live.

## When to use it, and when not

- **Use it when** an SDK agent's unit file or a skill's text is what you are editing, against a node with a
  gateway (the [Python scaffold](../../templates/governed-call-py/README.md)'s node, or any node with `http_port`),
  and you want the fleet to see each save without restarting anything.
- **Not when** the program declares in-process, as the Rust scaffold's nodes do through `run_capability_probes`
  (a change to `src/` is `cargo run`); or when you need a watch that records what it did for replay — this one polls
  and runs no node.

## Turn it on

This feature is turned on in code.

- [`Watch`](../../src/declare.rs) — holds the handles of one project's declarations against one gateway; `tick`
  reads, compares, checks and declares; `heartbeat` keeps the handles alive within their lease; `retract` drops them
  and deletes the skill templates the watch wrote.
- [`run`](../../src/declare.rs) — the command: once, or polled until Ctrl-C, which retracts.
- The token is `--token` or `MYCELIUM_GATEWAY_TOKEN`; the routes need `cap:write` for units and `llm:write` for
  skills ([rbac](../operations/rbac.md)) on a gateway built with `compliance` — the published node is; a node built
  without it checks no scope, so any valid bearer declares.
- The flags: `--gateway <url>` (default `http://127.0.0.1:8300`), `--token <bearer>` (else `MYCELIUM_GATEWAY_TOKEN`),
  `--watch`, `--poll-ms <n>` (how often the files are read), `--interval-secs <n>` (the heartbeat), `--lease-secs <n>`
  (the lease a declaration is held under), `--format text|json`. `--poll-ms` at or above a third of the lease is
  refused: the declaration would lapse between heartbeats.
- `--format json` prints one JSON object per event, schema `mycelium.declare/1` — once, a single line; under
  `--watch`, JSON Lines: `declared`, `refused`, `rejected`, `error`, `heartbeat_lost`, `retracting`, `retracted`
  ([the CLI's JSON documents](../reference/cli-json.md#mycelium-declare---format-json--myceliumdeclare1)).
- `a_unit_edit_is_redeclared_and_the_old_handle_retracted`, in [`src/declare.rs`](../../src/declare.rs): a real
  gateway node, a unit declared, resolved over HTTP, renamed, re-declared, and the old capability gone.

## See it work

[Compare the fleet with its files](../examples/bike-depots.md) shows it as a moving diagram and walks through the
code of [`bike_depots`](../../examples/README.md#the-capability-matrix), which CI runs on every change. It uses
`Watch` from the program, not the command: a changed file, and a refused one.

The CI job `Scaffold` runs it against the Python scaffold's node: declare, watch, an
edit reaching the fleet, a refused unit leaving the previous declaration, Ctrl-C retracting. The tests are in
[`src/declare.rs`](../../src/declare.rs): `a_unit_edit_is_redeclared_and_the_old_handle_retracted`,
`a_unit_wire_check_refuses_keeps_the_previous_declaration`,
`a_unit_the_gateway_refuses_is_rejected_once_and_its_previous_declaration_put_back`,
`a_lost_handle_is_declared_again_at_the_next_tick`, `a_unit_removed_from_the_directory_is_retracted`,
`a_refused_token_is_an_error_naming_the_route`, `a_skill_file_becomes_a_prompt_template` and
`every_event_has_a_json_line_and_the_text_is_unchanged`, `a_retraction_with_the_gateway_down_is_reported_failed`; against a
gateway that answers 503 on demand (ER13): `a_5xx_on_a_unit_declare_is_retried_at_the_next_tick`,
`an_edit_the_gateway_fails_leaves_the_previous_declaration_standing`, `a_skill_delete_the_gateway_fails_is_retried`,
`a_skill_written_in_a_failed_tick_is_still_tracked`, `a_rejected_unit_does_not_hold_back_the_rest_of_the_tree`,
`a_gone_units_failed_retraction_is_tried_again`, `a_503_heartbeat_keeps_the_live_handle`,
`a_persistent_delete_failure_does_not_churn`, beside `retract_deletes_the_skill_templates_too` and
`the_placeholder_warning_reads_the_template_as_the_renderer_does`; the JSON
form through the binary, once, refused and watched to Ctrl-C, is `declare_as_json_matches_its_goldens_once_refused_and_watched`
in [`tests/cli_json.rs`](../../tests/cli_json.rs), beside `a_retraction_the_gateway_does_not_answer_is_reported_failed` and
`a_ctrl_c_during_the_first_tick_retracts`.

## What it guarantees, and what it does not

- The declaration the fleet holds is the last one `wire-check` passed and the gateway accepted; a refused edit
  changes nothing — a unit the gateway refuses after the check passed (a reserved namespace, a stem-only section)
  keeps its previous declaration, which was never withdrawn, while the rest of the tree is declared, and the refusal
  is printed once, not retried every poll.
- A gateway that does not answer, or answers 5xx, 408 or 429, has not refused the content: the tick is an `error`,
  nothing is marked seen, and the next tick does the work again with no file changed (ER13). On the first tick of a
  run that is still exit 1, as before. A retry declares only what is not yet declared: a unit whose text is unchanged
  and whose handle is held is not declared again (review round 2).
- Under `--watch` a declaration lives under a lease the watch heartbeats within; if the watch dies, the node
  retracts it when the lease lapses, as for any SDK agent ([the lease](../develop/sdks-and-frameworks.md)).
  A handle the node no longer knows — after a node restart, or a lapsed lease — fails the heartbeat and is declared
  again at the next tick whether or not a file changed. Once, without `--watch`, no lease is sent: the declaration
  lives until the node stops or it is retracted, as an SDK agent's does.
- A good edit shows no gap (ER13): the new text is declared first and the previous handle retracted after, which
  ER10 makes safe — a node keeps the newer registration of a name whichever handle drops first
  ([§137](../guide/deprecations.md)). A gateway that fails the new declaration leaves the previous one standing.
- A unit with two `[[requirement]]`s of one name and different filters is refused (`422`, `requirement declared
  twice`). The check is per request: two unit files, or a stem's unit and a gateway declare, can still give one name
  two filters on one node, and its record carries the newest declaration's.
- A removed unit file is retracted; a removed skill file's template is deleted. A retraction the gateway does not
  confirm — a gone unit's handle, or an edited unit's previous one — is kept and tried again at every tick, an
  unchanged tick included, until the gateway confirms or the node answers 404. It is said: in the warnings of the tick
  that superseded it, then as an `error` on each unchanged tick while it lasts. It does not keep the tree unseen, so a
  DELETE that keeps failing re-declares nothing and the handles kept stay one per superseded registration (review
  round 2). At Ctrl-C it is retracted with the rest (a 404 counts as done), and one still unconfirmed is `failed` with
  exit 1 — never counted retracted; it lapses with its lease.
- A heartbeat forgets a handle only on a 404 — the node no longer knows it. Any other failure (no answer, 5xx) keeps
  the handle and is said; the next beat tries again, so a passing outage does not make the next tick declare a second
  registration that Ctrl-C would leave behind.
- The watch keeps every skill template it wrote until the gateway confirms its deletion (ER13): a tick whose PUT or
  DELETE fails is an `error` naming the skill, and the next tick tries again; a template written in a tick that failed
  later is still the watch's. A PUT the gateway answered with a refusal is not recorded; one it did not answer, or
  answered 502 or 504 (a proxy's — the node behind it may have written it), may have landed, and is. Ctrl-C deletes the templates too (`skills_deleted`, `skills_failed`). A template has no lease:
  one whose deletion fails stays until it is deleted.
- **The limit:** what the watch declared is this process's memory. A restarted watch does not know what its
  predecessor declared: the predecessor's units lapse with their lease under `--watch`, or live until the node
  restarts when declared once; a skill template whose file was removed while no watch ran stays at the gateway. The
  watch never deletes a template it did not write — another writer may own the name.
- The placeholder warning reads a template as the renderer does: `{{ input }}` is the input; a template with only
  context variables is told the input is not passed, not that it answers verbatim (R10-12).
- Under `--watch`, a Ctrl-C from the first tick's first request on is a retraction: the handler is installed before
  it, and before the files are first read. Before that — process start and argument parsing — and once, without
  `--watch`, Ctrl-C keeps its default.
  A second Ctrl-C during the retraction is not acted on; the retraction is bounded by the gateway's answers.
- It declares; it does not enforce. A unit's mandate and rule come back `not_enforced` from a node that attaches no
  evaluator, and the tick prints them.
- **Not built:** the plan's *Input*-class seam for a filesystem event source — the watch polls modification time and
  size, and a watched session is not something it records. The plan row is
  [`adopter-surface.md`](../plans/adopter-surface.md) X10.

### Declaring a unit file from Python or TypeScript

A Rust node reads its unit file at start. An SDK agent has no such start, so it hands the file's
text to its node instead. The node parses and validates it with its own loader — the same file
`mycelium wire-check` reads — and declares the unit's `[[capability]]`, `[[requirement]]` and
`[[group]]` sections under **one handle**. The SDKs carry text; neither ships a TOML parser.

The verbs:

| SDK | Call | Returns |
|---|---|---|
| `mycelium-py` | `agent.declare_units(toml_text, *, interval_secs=30, lease_secs=None)` | `UnitHandle` with `principal`, `declared`, `not_enforced` |
| `mycelium-py` | `agent.declare_from(path, **kwargs)` — reads the file, then `declare_units` | the same |
| `mycelium-ts` | `agent.declareUnits(tomlText, { intervalSecs?, leaseSecs? })` — read the file yourself | `UnitHandle` with `principal`, `declared`, `notEnforced` |

Both call `POST /gateway/units/declare`, scope `cap:write`
([rbac.md](../operations/rbac.md)). The body is `{"toml": "…", "interval_secs": n, "lease_secs"?: n}`;
the answer is

```json
{"handle_id": "…", "principal": "coop-matcher",
 "declared": {"capabilities": 1, "requirements": 1, "groups": 0},
 "not_enforced": ["[[lane]]"]}
```

What the node refuses, and what it only records (`gw_units_declare`, `src/agent/http/caps.rs`):

- **400** — the text is not TOML, or the unit file's own `validate()` refuses it (an empty
  `principal`, a bad constraint operator, a `[[mandate]]` with no operations, …). Nothing is
  declared: the node converts every section before it declares any.
- **422** — the file has a hosting section: `[hosts]`, `[[presence]]`, `[[activation]]` or
  `[[serve]]`. Those belong to a stem (`mycelium-stem`); an SDK agent hosts nothing.
- **403 `governed_group`** — a `[[group]]` whose name is under a live membership intent: its
  definition decides whom the governor can elect, so this route does not redefine it. Nothing is declared.
- **The causal fields** — every SDK verb that starts governed work (`A2aClient.send`, the prompt-skill `call`, the
  federation `call`, `set`) takes `correlation` and `parent`, sent in the body's `_meta` and carried onto the
  gateway's evidence records ([causal records](../features/causal-records.md)).
- **Accepted, not enforced** — `[[lane]]`, `[[mandate]]` and `[[rule]]` are taken as declarations
  and named in `not_enforced`. They inform `wire-check`; the node does not act on them.
- A `[[capability]]`'s `probe_url` is not run on this path: the capability is advertised as
  declared, for as long as the handle lives.

`drop()` sends `DELETE /gateway/capability/{handle_id}` and retracts the whole unit — every
capability, requirement and group it declared. Without `lease_secs` the node keeps re-asserting the
unit until that `DELETE` or a node restart, even if your process dies. With `lease_secs`, call
`heartbeat()` within every window (about a third of it is a safe beat); a missed window retracts
the unit as `DELETE` would.

## Go deeper

- Reference: [the unit file](../reference/unit-file.md) and [who reads which section](../reference/unit-file.md#who-reads-which-section).
- Guide: [language bridges](../develop/sdks-and-frameworks.md), where `POST /gateway/units/declare` is explained.
- No runbook and no design record; the plan row is the record.
- Code: [`src/declare.rs`](../../src/declare.rs), [`src/main.rs`](../../src/main.rs).
