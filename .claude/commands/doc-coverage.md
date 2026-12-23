Check that Mycelium's **reader pages are true and work when followed**: every capability has an example and a page
in each theme it belongs to, each page says what the code does, and each instruction, followed literally, succeeds.
Refresh `docs/analysis/doc-coverage.md` (the living grid, its calibration list and a dated changelog) as a diff.

**Boundary.** Reader pages and examples, against the code and the capability map. Not the wiki notebook
(`/wiki-lint`), not the persuasion surface — decks, papers, the positioning expansions, the README hero
(`/publication-lint`), not the scored project (`/mycelium-analysis`). The wiki is cited, never scored.

**When it runs.** It owns two checks of the docs housekeeping pass, `RELEASING.md` § 6b: the capability-map check
(Step 6, § 6b item 2) and the fresh-reader run (Step 7, § 6b item 1). § 6b says when they run and what blocks the tag;
Steps 6 and 7 give only the method, and where they seem to differ, § 6b governs. Between releases, the
grid (Steps 0–4) and the feature-pages pass (Step 5) run after a batch of feature PRs. It does not run per PR: that is
the gates and `/adversarial-review`.

## Rules

1. **Opening the page is the evidence.** A name-drop is not Clear. A cell is Clear only if a reader of that theme
   lands a correct model and an actionable next step, on a page addressed to them or linked from one, and the auditor
   opened the page and the code it points at. A table of contents is not evidence.
2. **An instruction must work when followed literally.** A setting, command, environment variable or version constant
   whose documented steps silently do nothing is **Thin**, not Clear. Check the value and the behaviour against the
   code, not the presence of the prose. Most calibration hits are this class.
3. **Never audit pages you wrote.** An auditor never judges a page it wrote or edited, in this run or before it; a
   fresh agent, one that has seen neither the fix nor the finding that led to it, does. This holds inside a run too:
   a page the synthesiser fixed in Step 4 is re-checked in Step 5 by a fresh agent. If none can be spawned, the pass is
   recorded as not independent, with the pages it covers.
4. **No history in a fix.** A page states what the library does now: no dates, PR or issue numbers, plan-row ids,
   version stamps or "used to"; the allowed version forms are the ones `CLAUDE.md`'s no-history rule names.
   `scripts/check-no-history.py` passes on every change; history goes to `CHANGELOG.md`, the plan or
   `docs/wiki/dev/history.md`.
5. **Code gaps are reported, not papered over.** When a gap is the code lacking what the page would describe, report
   it as a code gap. A fix that invents an API is worse than the gap.
6. **Principles are judged, never gated.** Every page is read against every principle on the one canonical list,
   [`docs/philosophy.md#principles`](../../docs/philosophy.md#principles), not a subset of it. A page that
   contradicts one is a finding.
7. **Fixes go through a PR.** A worktree branch, staged by path, `/adversarial-review` before merge.

## Preconditions: the gates, not this skill

`make check` is green on the audited commit, and so are CI's `test-coverage` job and `make doc-check`. Those cover
links in scoped files, front doors, positioning, feature-page structure, the example matrix, the KV-namespace
restatement, signed dispatch, sim seams and the test inventory. When they have landed, `check-no-history.py`,
`check-links.py`, `check-coverage-map.py`, `check-capabilities.py`, `check-example-pages.py` and
`sync-snippets.py --check` are green too. A gate not yet landed is named in the report as unchecked mechanics; this
skill does not redo it by hand. Human effort goes to three questions: is the prose true, does the example demonstrate
its feature, and does a fresh reader understand it.

## Step 0 — Baseline and diff

Read `docs/analysis/doc-coverage.md`: the grid, § Feature pages, § Fresh-reader runs, § Calibration, and the baseline
commit in § Re-run guidance. Then list what changed since it:

```bash
git log --first-parent --oneline <baseline>..origin/main -- docs/ README.md examples/ templates/ scripts/ \
  src/ 'mycelium-*/**' '*-mycelium/**' CHANGELOG.md docs/features/registry.toml
```

Quote each glob and end it in `/**`: a quoted pathspec ending in `/` matches nothing in git, so `'*-mycelium/'` would
drop `langgraph-checkpoint-mycelium` and `strands-session-mycelium` from the diff without a word.

Re-audit a capability only when its pages, its example or its code plausibly changed; carry the rest, marked
`carried`. A new capability gets a fresh row across every cell. With no material change, append a one-line changelog
entry and stop, except at a release: Steps 6 and 7 always run there.

## Step 1 — The inventory

The rows are the capability map, `docs/examples/capabilities.toml`, kept complete against the code by
`scripts/check-capabilities.py`. Until those land, the rows are the feature registry's entries
(`grep -nE '^name = ' docs/features/registry.toml`), the concept rows below, and every surface the derivations below
find that no entry holds. Run the derivations every time; a hand-kept list is what went stale before:

- **Concept rows** no registry entry or derivation holds, kept because readers get them wrong: the three layers; the
  scopes `Cluster · Group · Individual`, shared by signals and consensus; membership, with the cluster emerging from
  reachability and certificate admission and `cluster_name` only a label; groups (the three kinds, governed and
  ungoverned); legible emergence. When the capability map lands, each is a row of it or a finding.
- **Handles**, by return type, across the whole crate, so a handle in any `impl GossipAgent` block, behind `Option`,
  `Result` or `&`, is found: `grep -rnE 'pub fn [a-z_]+\(&self\) -> [^{]*Handle\b' src/` (`kv`, `mesh`, `schemas`,
  `consensus`, `service`, `capabilities`, `mcp`, `llm`).
- **Companions and SDKs**: `ls -d mycelium-*/ *-mycelium/ | grep -vE '^mycelium-core/|-free-tests/'`, fifteen
  packages: `mycelium-agentfacts`, `-blackboard`, `-commitment`, `-effects`, `-guardrails`, `-model`, `-py`,
  `-reason`, `-sim`, `-ts`, `-tuple-space`, `-wasm-host`, `-wiki`, `langgraph-checkpoint-mycelium`,
  `strands-session-mycelium`. Each README is a reader page; `mycelium-model` and `mycelium-sim` are tooling whose
  only reader page is their README.
- **Public API**: the re-exports of `src/lib.rs` and `mycelium-core/src/lib.rs`, and the KV namespace table.
- **Surfaces no gate lists**: the CLI verbs (`src/main.rs`), the gateway routes (`src/agent/http/*.rs`, with each
  route's declared public or closed status), the SDK verbs (`mycelium-py/src/mycelium/agent.py`,
  `mycelium-ts/src/agent.ts`), the unit-file keys (`docs/reference/unit-file.md` headings) and the guarantee and rule
  catalogues (`docs/reference/*-catalogue.json`).

A surface the derivations find and no row holds is a finding.

## Step 2 — The grid

Rows: capabilities. Columns: **Example · Developer · Operations · Security · Audit · Reference · Limitation**.

| Column | Home | Clear when |
|---|---|---|
| Example | `docs/examples/` and the program it names; today, the example index `examples/README.md` | Its matrix CI cell is ✓ or ✓ᵖ, and it would fail or print something different with the feature off |
| Developer · Operations · Security · Audit | the theme pages under `docs/develop/`, `docs/operate/`, `docs/secure/`, `docs/audit/`; until a page is refreshed, the page its row in the coverage map, `docs/coverage-map.toml`, names (`docs/guide/`, `docs/operations/`, `docs/threat-model.md`) | Rules 1 and 2, and the checks of Step 3 |
| Reference | `docs/reference/` (configuration, unit file, CLI JSON, metrics, catalogues, glossary), `docs/features/`, rustdoc, the SDK READMEs, the agent guide `docs/reference/agent-skills/fleet.md` | The entry exists, matches the code and links the theme page |
| Limitation | a present-tense **Limitations** section on the page, each item linking a `docs/operations/what-is-proven.md` anchor | The ledger row exists and says what the page says |

A theme cell is **N/A** when the capability's chapter does not route to that theme; say why in one line. WHY is not a
column: every theme cell answers it — what is promised, by whom, at what strength, and what is not promised. An agent
promises only its own behaviour, so a cell that states a guarantee without its promiser or its strength is Thin.

Verdicts: **Clear** (cite `file:section`) · **Thin** (present but partial, mis-homed with no link, or the how missing)
· **Missing** · **N/A**. A Clear verdict on a page whose row in `docs/coverage-map.toml` is `old` is written
`Clear (old)`: the refresh rewrites it, so it is re-checked then. Until the coverage map lands, every page outside
`docs/examples/` and the four theme directories counts as `old`, and the cell names the page it was found on.

## Step 3 — The checks on each cell

1. **True.** Open the code the page points at. A stated default, refusal, scope, bound or setting effect the code no
   longer has is Thin; a feature that changed shape under the page (a renamed setting, a removed verb) is Missing.
2. **Works literally** (rule 2).
3. **Snippet provenance.** Each code block beyond a one-line command or a config key is pulled by anchor
   (`<!-- snippet: <path>#<anchor> -->`) from an example whose CI cell is ✓ or ✓ᵖ, or from a test observed executed
   and matched by no entry of `scripts/test-coverage-exceptions.txt`. A region only compiled and compared carries
   "compiled and checked; not run". An unsourced block is Thin.
4. **Limitations.** Each links a `what-is-proven.md` anchor, and that row still says what the page says.
5. **Scheduled changes.** A behaviour counted now and refused in a named release that has not shipped yet has a
   *Scheduled change* box on the page of the capability it changes, naming the release and the action. Find the open
   windows in the table of `docs/guide/deprecations.md`: the rows whose release column says counted now and refused
   in a later release, and whose refusal row is absent or still `unreleased` at the newest tag
   (`git describe --tags --abbrev=0`). Do not grep every line that says "counted" or "refuse": most are closed.
   The box is the docs style's *Scheduled change* admonition; until the site defines its syntax, a blockquote opening
   `> **Scheduled change.**`. No box is Missing, and Tier 1. No page carries one yet, so until the refresh adds them
   every open window is Missing: that is the expected floor, not a regression.
6. **Security-bearing cells state the invariants the reader relies on**: a record that decides authority is signed
   by its owner and verified at read, and its absence fails closed (`docs/wiki/dev/owner-signed-records.md`); an ack
   names its rung and nothing above it, and a timeout is `DeliveryUnknown`; a replay holds only through the sim
   seams, which are off in every shipped build. A cell that implies more is Thin.
7. **Principles** (rule 6).
8. **No history** (rule 4). Judge each finding `check-no-history.py` reports but does not enforce.

## Step 4 — Fan out, synthesise, fix

Partition the rows by the map's areas into three to five clusters, and dispatch one `general-purpose` agent per
cluster in a single message. Give each the rules, the grid and Step 3 verbatim. Its final message is its report,
read by the synthesiser: a verdict per cell with `file:section` or the named gap, ending with its cluster's top three
gaps and a one-paragraph fix for each.

Merge into one grid (✓ / ~ / ✗ / —). Rank the non-✓ cells: **Tier 1**, real holes (✗, an instruction that fails, a
missing Scheduled-change box, a security cell that overclaims); **Tier 2**, content that exists but is mis-homed;
**Tier 3**, discoverability. The headline is the **floor** — capabilities with no Clear cell — and the Tier 1 count,
not a percentage. Fix page gaps (rules 4, 5, 7); verify every anchor added by opening the rendered link, since
GitHub's slugs turn an em-dash or `?` into `--` or drop it, and a hand-written anchor misses.

## Step 5 — The feature-pages pass

`scripts/check-feature-pages.py` checks each page's sections, links, settings, code items and tests. It does not read
prose. This pass does, under the same rules; re-audit a page only when it, a page it links or the code it names
changed since the last pass. A page fixed in Step 4 of this run goes to a fresh agent (rule 3). The four questions,
verbatim:

1. **Is the description still true of the code?** Step 3's check 1, on *What it is* and *Turn it on*.
2. **Does the example demonstrate the feature, or merely run?** Open the example row or the test *See it work* names.
   It demonstrates the feature only if it would fail or print something different with the feature off or broken. A
   node that happens to have the feature, or a test that asserts only that a call returned, is Thin.
3. **Do the plan rows, the Limitations and the ledger agree, both ways?** Read the feature's machine-only
   `plans = [...]` key in `docs/features/registry.toml` (each entry `docs/plans/<file>.md#<anchor>`, or a file and a
   row id) and open each row. A *not built* item with no Limitation, a Limitation with no ledger row, and a Limitation
   for something the row has delivered are each a finding. Then `git grep -n -i -e '<feature name>' -e '<page slug>'
   -- docs/plans/`: a plan row that bears on the feature but is missing from `plans` is a finding. The page names no
   plan row. **Depends on the feature-page contract PR**, which adds the key and its gate check; until it merges,
   read the plan links the page carries and mark the answer `pre-plans-key`.
4. **Which features merged since the baseline lack a true page?** From
   `git log --first-parent --oneline <baseline>..origin/main` and the CHANGELOG, list every feature added or changed.
   A finding, naming the PR: a feature PR that left its page or its `plans` entry unchanged with no stated reason the
   page stayed true; any `page = "todo"` entry; a configuration field, route or SDK verb outside the gate's seven
   sources that no page covers.

Record each page's verdict, the pass date and its baseline commit in `## Feature pages`.

## Step 6 — The capability-map check (release housekeeping)

The method for § 6b item 2, on the release candidate's commit, against the previous release tag:

1. `scripts/check-capabilities.py` and the example-page gate, `scripts/check-example-pages.py`, are green (not
   `check-feature-pages.py`, the gate Step 5 means). Until one lands, say so and do its check by hand.
2. List every capability added or changed since the tag, of each kind § 6b counts: a registry feature, an HTTP route,
   an SDK verb, a CLI subcommand, a Cargo feature. Take them from `git diff <prev-tag>..HEAD --
   docs/examples/capabilities.toml` and, always, from Step 1's derivations run at both commits and compared, plus
   `git diff <prev-tag>..HEAD -- docs/features/registry.toml Cargo.toml`. The CHANGELOG is a cross-check, not the
   source: a route with no CHANGELOG line is still a capability. Each added one is carried by an example page or a
   stated fallback (a Limitation linking its ledger row), and has a page in each theme its chapter routes to. Each
   changed one is re-audited by Steps 3 and 5.
3. A capability with neither is a Tier 1 finding, and § 6b says the release waits for it. Record the result as a
   changelog entry naming the tag pair.

## Step 7 — The fresh-reader run (release housekeeping)

The reader is an agent that wrote none of the pages and has no context: no wiki, plans, this skill, the coverage
artifact, or checkout beyond what a page tells it to fetch. It starts at the site's Home built from the candidate's
commit (until the site exists, `README.md`) and follows the journey literally: chapter 1 from the candidate's
published binary (a MINOR may use a Release dry run's artifacts), then chapter 1 and every changed chapter at a
MINOR, every chapter at a MAJOR. Until the journey exists, it follows the README's path and the first-hour tutorial.
Its prompt, verbatim:

> Follow these pages exactly as written, on a clean machine. Record every deviation as a defect: a command that
> fails, output that differs from what the page says you should see, a step the page assumes, a term used before it
> is defined, a link that does not lead where it says. For each, give the page, the step and what you observed. Do
> not fix anything and do not look outside what the pages tell you to open.

Each defect is fixed, one PR per surface, or stated on its page before the tag (§ 6b item 1). A repeat run, after
fixes, uses a new reader that has seen no earlier transcript, finding or fix. Record each run in
`## Fresh-reader runs` (date, commit, chapters, defects and their fixes); its transcript goes with the release's
evidence.

## Step 8 — Calibration

Whenever a cell marked Clear in a prior run is later found Thin or Missing — by this skill, a fresh reader, a user or
a support question — append to `## Calibration`:
`{date}: {capability}·{column} was Clear in run {n} but {what was missing} (found by {what})`.
It measures whether Clear predicts reality, as the calibration ledger in `docs/analysis/ratings.md` does for the
self-audit. A cell with repeated hits gets structural scepticism, not a re-asserted ✓.

## Step 9 — Persist and report

Refresh `docs/analysis/doc-coverage.md` (exempt from the history lint, a record): a dated changelog entry at the top
naming what moved, the grid, the ranked gaps with their fixes, § Feature pages, § Fresh-reader runs, § Calibration,
and § Re-run guidance's baseline set to this run's commit. Lead the report with the floor and the Tier 1 count, then
the grid. Propose a new artifact or wiki section if one seems warranted; never add one unprompted.
