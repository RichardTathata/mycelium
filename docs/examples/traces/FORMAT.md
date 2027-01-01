# Flow trace format, versions 1 and 2

`mycelium-flow-trace` is the documentation site's format for an example's animated diagram, whatever its
source: a run an example recorded, or a scene written by hand. **Version 1** is a recorded run as `/state`
snapshots, played back through the example's own canvas renderer (`docs/assets/viz/<name>.js`). **Version 2**
is a scene in the visual vocabulary — components, messages and state changes — drawn by the generic renderer
(`docs/assets/viz/generic.js`); it is either **authored** (a hand-written illustration of the pattern, checked
in under `docs/examples/scenes/`) or **recorded** (written by an example's `--record` mode). Playing a trace back
re-runs nothing: a recording is labelled "Recorded illustration of one run; not a replay." CI records each
recorded trace from the example at the commit it builds; recorded traces are not committed
(`docs/examples/traces/*.jsonl` is ignored by git). The player (`docs/assets/flow-player.js`) refuses any other
version.

Version 1 follows; [version 2](#version-2-a-scene-for-the-generic-renderer) is below it.

A trace is UTF-8 JSON lines: one JSON object per line. Blank lines are ignored. The first line is the
**header**; every later line is a **snapshot**.

## The header

The player refuses a trace whose `format` is not `mycelium-flow-trace`, or whose `version` it does not
read, and shows the reason in place of the animation.

| Field | Type | Meaning |
|---|---|---|
| `format` | string | Always `"mycelium-flow-trace"`. |
| `version` | integer | `1` for this document. A change a version-1 player would misread raises it. |
| `example` | string | The example that recorded it, such as `"microgrid_viz"`. |
| `source` | string | `"recorded"`. |
| `git_sha` | string or null | The commit the example was built from: the commit checked out and compiled. On a pull request in CI that is the merge commit (`GITHUB_SHA`, which `git rev-parse HEAD` reads back after checkout), not the pull request's head. `null` when not set. The player shows its first seven characters, and the docs workflow fails if it differs from the commit checked out. |
| `pr_head_sha` | string or null | On a pull request, the head commit of the pull request, for reference; `null` otherwise. |
| `crate_version`, `target`, `run` | string | The example crate's version, the architecture and operating system it ran on, and the command. |
| `cargo_lock_sha256` | string or null | SHA-256 of `Cargo.lock` in the tree that was built, so a trace names its dependency set; `null` when not set. A label: nothing reads it to judge whether a trace is current. |
| `features` | array of strings | The example's Cargo features that were on. |
| `config` | object | What fixes the run: the seed, the tick count, the simulated tick and phase lengths, and the rates. Its keys belong to the example. |
| `steps` | integer | How many walkthrough steps the run marks. |
| `recorded_by` | string | `"ci"` when recorded in CI, `"local"` otherwise. |

Example (one line in the file):

```json
{"format":"mycelium-flow-trace","version":1,"source":"recorded","example":"microgrid_viz","git_sha":"0123abc…","pr_head_sha":null,"crate_version":"…","target":"x86_64-linux","run":"cargo run -p mycelium-blackboard --example microgrid_viz -- --record …","cargo_lock_sha256":"9f2c…","features":[],"config":{"seed":"0x123456789abcdef0","ticks":120,"tick_ms":600,"phase_ms":200,"post_until_tick":72,"posts":"1 on tick 0, then per 16 ticks: 2 per tick for 8, 1 every 4th tick for 8","charge_ticks":[1,3]},"steps":5,"recorded_by":"ci"}
```

## Snapshot lines

Each snapshot is the object the example serves at `/state`, with these fields first:

| Field | Type | Meaning |
|---|---|---|
| `t` | number | Milliseconds since the start of the run, in simulated time. Never decreases from one line to the next; the player refuses a trace where it does. |
| `tick` | integer | The recorder's tick. |
| `phase` | string | Which part of the tick the snapshot follows. For `microgrid_viz`: `read`, `claim` or `post`. |
| `step` | integer, optional | Marks the snapshot where walkthrough step `step` happens. Steps are numbered from 1, each is marked once, and in order (1, 2, 3, …); the player refuses a trace whose marks break that, and one whose header `steps` differs from the number marked. |
| `note` | string, with `step` | One sentence saying what happens at that step. The player shows it as the caption. |

The rest of the line is the example's `/state` object, unchanged. For `microgrid_viz`: `generation`,
`posted_total`, `available`, `pool` (`id`, `kwh`), `battery_claimed`, `charger_claimed`,
`forecaster_sees`, `tariff_sees`, `recent` (`id`, `kwh`, `by`; the latest acks first), `holding`
(claimed and not yet acked: `id`, `kwh`, `by`) and `exactly_once_ok`.

## Seeking a version-1 trace

A version-1 trace is seeked by snapshot: jumping to snapshot `i` re-runs the renderer's `ingest` over
snapshots 0 to `i`, with a seeded jitter source, so the scene is what playing forward to `i` gives
(`docs/assets/flow-player.test.mjs` checks every step, and the published trace in CI). Between two
snapshots nothing changes but the renderer's transients. This is accepted for snapshot traces; the pure
`render(trace, t)` contract, where any instant draws the same from a keyframe as from 0, is version 2's, and
the generic renderer meets it.

## What the recorder checks

The recorder exits non-zero, and CI fails, when the run does not show what the example page says it
shows, and it writes no trace then: it writes beside the path and renames only on success, so a trace that an
earlier run left there stays. For
`microgrid_viz`: a step is missing or out of order; a read changed the pool; a claimed fact is still in the
readable pool; a fact was handed out twice, or acked without being held; a fact is still held at the end;
or the posted and consumed counts differ once the pool has drained. Its tests feed each of these checks a
run that goes wrong (`cargo test -p mycelium-blackboard --examples`).

## Version 2: a scene for the generic renderer

Every line is a JSON object. Line 1 is the header; every later line is an **event**.

### The header

| Field | Type | Meaning |
|---|---|---|
| `format`, `version` | string, integer | `"mycelium-flow-trace"`, `2`. |
| `source` | string | `"authored"` (captioned *Illustration of the pattern.*) or `"recorded"` (captioned *Recorded illustration of one run; not a replay.*, with the commit). |
| `example`, `crate`, `title` | string | The example, its crate, and the diagram's accessible name. |
| `descr` | string | Authored: one or two sentences on the whole scene. It is the static figure's description (`scripts/scene-to-mermaid.mjs`), which needs it. |
| `patterns` | array of strings | The vocabulary's pattern ids the scene draws (`"P12"`). |
| `concepts` | array | Optional `{tag, name, gloss}`, as an example's concepts box. |
| `anchors` | array of paths | Authored: the source files whose names the scene uses; `scripts/check-scene-names.py` greps them. |
| `build` | object | Recorded: `commit`, the commit built (as version 1's `git_sha`: `MYCELIUM_TRACE_GIT_SHA`, else `GITHUB_SHA`, so the merge commit on a pull request; null only outside CI with neither set), `pr_head` (the pull request's head, or null), `version`, `features` (the crate features the example was built with), `target`, `rustc` (null). A label only; nothing reads it to judge freshness. |
| `config` | object | Recorded: string → string, what fixed the run. |
| `run` | string | The command that produced it. |
| `duration_ms` | number | The scene's length. |
| `components` | array | `{id, kind, label, layer, x, y, x2?, y2?, sealed?, durable?, hidden?, decorations?}`. `kind` is a glyph kind (`node`, `gateway`, `provider`, `capability`, `store`, `operator`, `client`); `layer` a colour token (`I`, `II`, `III`, `IV`, `companion`, `gateway`, `audit`); `x, y` the landscape position and `x2, y2` the portrait one, as fractions of the stage (portrait is derived by swapping the axes when absent); `decorations` from the closed table (below). At most 12 on stage at once. |
| `groups` | array | `{id, label, layer, members, decorations?}`: a ring around its members; it carries only the `floor` decoration. |
| `domains` | array | Optional `{id, label, members}`: a dashed region around one fleet or one trust domain. |
| `edges` | array | `{id, from, to}`: the routes the scene uses, drawn idle until a glide is on them. |
| `steps` | array | `{n, label, t, at?, alt}`, numbered from 1, in time order; `alt` (required) is the step's text alternative and the caption; `at` is the component whose numeral marks the step. |

### Events

Every event has `t` (ms of scene time), `seq` (rising through the file) and `ev`. **`t` never falls in `seq`
order**, so a keyframe's state is the fold of every event before it. Unknown fields are ignored (a recording
keeps `obs_ms`, the recorder's own elapsed ms when it saw the event).

| `ev` | Fields | Meaning |
|---|---|---|
| `msg` | `kind`, `from`, `to`, `outcome?`, `label?`, `layer?`, `rule?`, `reason?`, and for one kind only: `scope?`, `route?`, `relay?`, `copy?`, `reply?`, `rung?` | A glide of 750 ms (a `kv_write` pulses `to` and nothing glides). `kind` is one of the 14 motions (`kv_write`, `gossip`, `anti_entropy`, `signal`, `propose`, `vote`, `decide`, `install`, `call`, `receipt`, `seal`, `deposit`, `withdraw`, `command`); `outcome` one of `delivered` (default), `refused` (which needs a `reason`), `superseded`, `suppressed`, `timeout`, `empty`. What arrives changes nothing by itself: write a `state` event 750 ms later. |
| `state` | `on`, `set`, `deco?`, `rule?`, `reason?` | Without `deco`: glyph properties `value`, `held`, `suspect`, `dead`, `ttl_ms`, `elected`. With `deco`: that decoration's properties. A `rule` is shown beside `on` until the step ends. |
| `state` on a group | `on`, `set: {members}` | Who is in the ring from now on. |
| `partition`, `heal` | `edges` | The named edges are cut, or whole again. |
| `add`, `remove` | `on` | A component appears or leaves. |
| `step` | `n` | Step `n` begins; its `t` equals the header's. |
| `keyframe` | `state` | Optional: the folded state so far, so a seek need not fold from 0. The renderer refuses a keyframe whose state is not the fold of the events before it. |
| `note` | `text` | Overrides the caption until the step ends. |

Decorations (`deco`) and their properties: `chip` (`name`, `fill`: `none`, `hollow`, `installing`, `filled`),
`slot`, `quorum`, `mandate`, `chain`, `buckets`, `trace`, `cards`, `bins`, `gauge`, `floor` (`name`, `floor`,
`ceiling`, `count`), `cert`, `offers` — the vocabulary's closed table, with `name` added to `floor` so the ring
can show the capability it counts, and `none` added to `chip` for no chip. Each sits only on the glyph kinds that carry
it (a chain on a store, a slot on a node), and the renderer refuses anything else, a value of the wrong type included.

The fields of one message kind:

| Field | On | Values |
|---|---|---|
| `scope` | `signal`, `propose` | `Cluster`, `Group:<name>`, `Groups:<a,b>`, `Individual:<node>` |
| `route` | `signal` | `direct` (default) or `flood`: no direct route, drawn as a hollow dot |
| `relay` | `signal` | `true` where the node passes the signal on and its handler does not run: a hollow tick |
| `copy` | `withdraw` | `true` when the store keeps the item (a read) |
| `reply` | `command` | `true` on the way back |
| `rung` | `receipt` | `1` to `4`, or `"unknown"` |

[`docs/templates/scene.py`](../../templates/scene.py) writes a scene without counting milliseconds.
[How to read the diagrams](../reading-the-diagrams.md) shows every glyph, motion, outcome and mark. Its scenes are the
closed lists' own test: `generic.test.mjs` fails when the renderer accepts a mark that no legend scene shows.

### Drawing is a pure function of time

`frameAt(scene, t)` folds, from the latest keyframe at or before `t` (or the header), every event with a higher
`seq` and `t_e ≤ t`; and draws every `msg` with `t − 750 < t_e ≤ t` from the whole file at `(t − t_e) / 750` of
the way along its edge. `docs/assets/viz/generic.test.mjs` checks that a frame drawn from a keyframe equals the
frame drawn from 0 (and, for the authored scenes, that nothing covers a glyph, a name or a decoration), at every step start, event, glide midpoint, keyframe and 50 seeded points, in both layouts.

### What `first_stem_fleet --record` checks

It exits non-zero, and writes no trace at the path, unless the six walkthrough steps are seen in order (the catalogue reaches the stems; a stem
elects itself; an install starts; an install completes; a stem is stopped; another stem elects itself), the seed
resolves two providers before the stop, a stem other than the stopped one completes an install after it, the
seed ends with two providers and neither is the stopped one, and every rule the trace names is in the wasm
host's rule table. Before it notes the call and the stop, it takes every decision the stems have made so far, so
a decision made before the stop cannot be read as an answer to it. Its tests feed these checks runs that go wrong
(`cargo test -p mycelium-wasm-host --examples`). Its components, positions and step labels come from the authored
scene, so the two share a picture.
