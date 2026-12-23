# Flow trace format, version 1

`mycelium-flow-trace` is the documentation site's format for an example's animated diagram, whatever its
source: a run an example recorded, or (from version 2) a scene written by hand. The flow player
(`docs/assets/flow-player.js`) plays a version-1 trace back through the example's own canvas renderer
(`docs/assets/viz/<name>.js`). Playing a trace back re-runs nothing: the page labels it "Recorded
illustration of one run; not a replay." CI records each trace from the example at the commit it builds;
traces are not committed (`docs/examples/traces/*.jsonl` is ignored by git).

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
{"format":"mycelium-flow-trace","version":1,"example":"microgrid_viz","git_sha":"0123abc…","cargo_lock_sha256":"9f2c…","features":[],"config":{"seed":"0x123456789abcdef0","ticks":120,"tick_ms":600,"phase_ms":200,"post_until_tick":72,"posts":"1 on tick 0, then per 16 ticks: 2 per tick for 8, 1 every 4th tick for 8","charge_ticks":[1,3]},"steps":5,"recorded_by":"ci"}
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
shows, and it leaves no trace at the path (it writes beside it and renames only on success). For
`microgrid_viz`: a step is missing or out of order; a read changed the pool; a claimed fact is still in the
readable pool; a fact was handed out twice, or acked without being held; a fact is still held at the end;
or the posted and consumed counts differ once the pool has drained. Its tests feed each of these checks a
run that goes wrong (`cargo test -p mycelium-blackboard --examples`).
