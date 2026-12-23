# Flow trace format, version 1

A flow trace is a recorded run of an example, which the documentation site's flow player
(`docs/assets/flow-player.js`) replays through the example's own canvas renderer
(`docs/assets/viz/<name>.js`). CI records each trace from the example at the commit it builds; traces are
not committed.

A trace is UTF-8 JSON lines: one JSON object per line, no blank lines in between that carry meaning. The
first line is the **header**; every later line is a **snapshot**.

## The header

The player refuses a trace whose `format` is not `mycelium-flow-trace`, or whose `version` it does not
read, and shows the reason in place of the animation.

| Field | Type | Meaning |
|---|---|---|
| `format` | string | Always `"mycelium-flow-trace"`. |
| `version` | integer | `1` for this document. A change a version-1 player would misread raises it. |
| `example` | string | The example that recorded it, such as `"microgrid_viz"`. |
| `git_sha` | string or null | The commit the example was built from (`GITHUB_SHA` in CI); `null` when not set. The player shows its first seven characters. |
| `cargo_lock_sha256` | string or null | SHA-256 of `Cargo.lock` at that commit, so a trace names its dependency set; `null` when not set. |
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
| `step` | integer, optional | Marks the snapshot where walkthrough step `step` happens. Each step is marked once, and steps are marked in order. |
| `note` | string, with `step` | One sentence saying what happens at that step. The player shows it as the caption. |

The rest of the line is the example's `/state` object, unchanged. For `microgrid_viz`: `generation`,
`posted_total`, `available`, `pool` (`id`, `kwh`), `battery_claimed`, `charger_claimed`,
`forecaster_sees`, `tariff_sees`, `recent` (`id`, `kwh`, `by`; the latest acks first), `holding`
(claimed and not yet acked: `id`, `kwh`, `by`) and `exactly_once_ok`.

## What the recorder checks

The recorder exits non-zero, and CI fails, when the run does not show what the example page says it
shows. For `microgrid_viz`: a step is missing or out of order, a read changed the pool, a fact was
claimed twice, or the posted and consumed counts differ once the pool has drained.
