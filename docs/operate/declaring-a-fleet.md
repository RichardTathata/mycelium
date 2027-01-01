---
theme: operate
---

# Write down what the fleet should have

```mermaid
flowchart LR
  accTitle: Unit files are checked before anything runs
  accDescr: Each program has a unit file that says what it offers and what it needs. A check reads all files together and names what would not fit. Only then are the nodes started, and each one declares its own file.
  A["scales.toml<br/>offers garden/weigh"] --> W{{"mycelium wire-check"}}
  B["kitchen.toml<br/>needs garden/weigh"] --> W
  W -->|"fits"| RUN(("start the nodes"))
  W -->|"does not fit, and why"| A
```

## What it is

A unit file says what one program offers and what it needs, in a few lines of TOML. Keep one for each program, side by side in
one directory. `mycelium wire-check` reads the directory and tells you what would not fit, before anything runs.

## Why it matters

In Riverside somebody renamed `garden/weigh` to `garden/scale` in one program. Nothing crashed. The kitchen just never found
any scales again, and it took a day to see why. With the files side by side, the check says it in a second.

## When to use it, and when not

- **Use it** as soon as two programs depend on each other, and in your build.
- **For hosts that install components,** the file is not only for the check: [stems](../develop/a-fleet-that-grows.md#run-stems)
  read it and do what it says.
- **Not** as a way to start programs. The file starts nothing; your platform does.

## How

### Say what each program offers and needs

<!-- snippet: tests/fixtures/pages/garden/scales.toml#scales -->
```toml title="tests/fixtures/pages/garden/scales.toml"
principal = "north-garden"

# What this unit offers.
[[capability]]
ns        = "garden"
name      = "weigh"
schema_id = "garden/harvest/v1"
ttl_secs  = 30                 # how often the offer is renewed

[capability.attrs]
max_kg = 200
```

<!-- snippet: tests/fixtures/pages/garden/kitchen.toml#kitchen -->
```toml title="tests/fixtures/pages/garden/kitchen.toml"
principal = "kitchen"

# What this unit needs.
[[requirement]]
ns        = "garden"
name      = "weigh"
schema_id = "garden/harvest/v1"
attrs     = { max_kg = { gte = 100 } }
```

Values have a type. An offer of `200` is not matched by a question for `100.0`.

### Check them together

`mycelium wire-check deploy/units` ends with 0 if all needs can be met, with 1 if not, and with 2 if it could not read a file.
If you also have descriptions of installable components, add `--library <dir>`; with schemas, `--schemas <dir>`.

| It says | It means |
|---|---|
| `unwired requirement` | nobody offers this |
| `schema-only mismatch` | somebody offers it, with another schema |
| `type-cross constraint` | the two sides use different types, so they never match |
| `unhostable entry` | a component would fit, but no host may or can take it |
| `presence unhostable` | a floor cannot be reached with these hosts |
| `single provider` (a warning) | only one program offers this. If it stops, nobody does |

[All findings](../features/unit-files-and-wire-check.md#findings-flags-and-exit-codes) are in the reference. Run the check in
your build, next to your tests. `--format json` is for programs, and `--format dot` draws a picture.

### Who reads the file when the fleet runs

| Your program | What it does with the file |
|---|---|
| a stem | reads it at start: `mycelium-stem --units <file>`. It offers, needs and hosts what the file says |
| a Python or TypeScript program | sends it to a node: `mycelium declare <project> --watch` does it again on each change, as long as the check passes ([declare](../features/declare.md)) |
| a Rust program | makes its offers in code, or reads the file and calls `run_capability_probes` |

The program `mycelium` itself does not read it. The parts on rules, mandates and lanes (steps that hand work to each other) are read by the check, and for rules by a
node that is [told to enforce them](../features/declared-authority.md). To write a rule down does not turn it on.

### Declare work that comes back every day

<!-- snippet: tests/fixtures/pages/schedule.toml#schedule -->
```toml title="tests/fixtures/pages/schedule.toml"
[[schedule]]
id          = "close-the-day"
period_secs = 86400            # once a day
phase_secs  = 75600            # at 21:00 UTC
holders     = { ns = "office", name = "ledger" }   # only nodes that offer this take part
```

One of the nodes that match `holders` does the work. If it stops, another takes over. Your program supplies the work, with
`agent.run_schedule(&declaration, work)` in Rust, and over the gateway from
[the other languages](../features/recurring-work.md). A stem refuses a file with a schedule, since it has no work to supply.

- There are periods of up to a week and a shift within the period. There is no calendar and no time zone: the time is UTC.
- If the fleet was down when the work was due, `on_missed` decides: leave it out (this is what happens if you say nothing), do
  each missed run late, or do one run for all of them.
- If the network is cut, each side may do the run. Give what the work does the run's `operation_id`, so that the receiver can
  recognise the second one.
- To change the time, use a new `id` and take the old one away afterwards. Nodes that disagree on the time of one `id` do
  nothing at all.

### Try to break it

`mycelium test --faults deploy/units --config node.toml` starts a small fleet from your files on your machine, stops nodes, cuts
connections and revokes keys, and says what held ([fault classes](../features/test-faults.md)).

## Limitations

- **Limitation:** the check says what can fit, never what does. Whether a program runs, and which one is chosen, is known only
  when the fleet runs ([wire-check](../features/unit-files-and-wire-check.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** work on a schedule can run twice, one time on each side of a cut network
  ([recurring work](../features/recurring-work.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a Python or TypeScript program cannot host components. A file that says so is refused
  ([who reads which section](../reference/unit-file.md#who-reads-which-section)).

## Examples that show this

- [Three stems install a service](../examples/first-stem-fleet.md#step-1): one unit file, read by three hosts, and a check that
  each provider belongs to a unit that may host it.
- [The units of the examples](../../examples/units/README.md): a directory of unit files for each example. Your build can run
  the same check as ours.
- <a id="both-ways"></a>`make examples-both-ways DEMO=provisioning` runs the same story twice: once written in Rust, once with
  unit files and stems. It needs Docker.

## Reference

- [The unit file](../reference/unit-file.md): every section and every field.
- [Unit files and wire-check](../features/unit-files-and-wire-check.md), [declare](../features/declare.md),
  [recurring work](../features/recurring-work.md).
