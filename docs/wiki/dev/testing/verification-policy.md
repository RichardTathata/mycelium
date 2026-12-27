# Verification policy — check what the change did not describe

↑ [testing](testing.md) · adopted 2026-10-06; rule 5 agreed 2026-10-19 and stated 2026-11-07 (`CLAUDE.md` § Verification policy)

**The rule this page exists for: a change is verified against the surface it touches, not against its own
description.** A test, a review or a release gate derived from the change's description can only confirm
what the author already thought of. The defects that survive green CI and repeated analysis runs sit at the
edges a description never names: a sibling function, another door to the same setting, a promise in the plan
that did not make it into the PR, a test file missing from an allow-list.

## Why — the evidence (2026-10-06)

Every one of these passed CI, a fail-first witness, and at least one analysis run, and was found only when
an auditor enumerated surfaces from the code instead of the description:

| Gap | The check that passed | What it was derived from |
|---|---|---|
| TypeScript `scatterGather` refused 400 on every call for four months | a contract test with a mocked `fetch` | the line being changed (its timeout), not the request body |
| the same `kind`/`method` mistake fixed in `rpcCall` (2.15.0), left in `scatterGather` one function down | that fix's test | the reported site, not its siblings |
| R9 bounded the two runtime setters; `POST /gateway/govern/timing` still published any value | a fail-first test on the setters | the finding's named sites — while the change's own log said *one bound, three doors* |
| A3 marked merged with its history source unbuilt | the evaluator's tests | the PR, not the plan row's promises |
| S5's *corrupt content stays distinguishable* not built | the client's new error | the client half of the promise |
| five node-free Python test files in no CI job | CI green | an explicit file list, which fails open |
| the C7 bypass matrix's member rows (2026-12-06): refused on `ConflictingAppointments` — two grants for one scope and epoch on one node — and passing with the revoking checkpoint removed | the matrix itself, green since 2026-09-26 | the refusal it expected, not its cause: no plant for those doors, no unrevoked control. A refusal test needs a plant, a control that differs only in the cause, and the verdict asserted by name |

## The five rules

1. **Enumerate before fixing.** Before changing an invariant — a bound, a refusal, a field name, a durability
   rule — list every entry point that reads or writes the same thing (setters, HTTP routes, SDK verbs in each
   language, config loading, env overrides, intents, sibling functions with the same shape), with the grep
   that found them, in the PR. Test each, or say in the PR why one is out of scope.
2. **Plan rows close on evidence.** A delivery-table row is marked merged only beside a quotation of each of
   its promises and the code or test that delivers it. A promise not delivered is written as *not built* in
   the row, never left implied. The check is made by an agent or person who did not write the PR.
3. **CI collects tests by discovery, not by list.** A test runner is pointed at a directory (`--test '*'`, a
   pytest directory, bare `jest`), and a test that needs a live node skips when no node is configured — except in
   the step that brings the node up, which sets the suite's `*_LIVE_REQUIRED` guard so a missing node fails. A
   name is used only to select what a feature or cfg gate confines to a few tests (`--test decision_trace_replay`
   under `sim`, each fuzz target), and `check-test-inventory.py` proves every test requirement has a step.
4. **Independent adversarial review after each PR.** Before merge, an agent other than the author — with no
   access to the author's reasoning, given only the diff and the repository — enumerates the surfaces the
   change touches and tries to break them: siblings, other doors, the plan row's promises, literal execution of
   every instruction the PR adds. `/adversarial-review` is the procedure; its findings are fixed or answered in
   the PR before merge.
5. **A feature's page changes with the feature.** A PR that adds or changes a feature adds or updates its page
   under [`docs/features/`](../../../features/README.md) and its entry in
   [`registry.toml`](../../../features/registry.toml), and the independent reviewer of rule 4 checks both. One
   exception, stated in the PR: a change that leaves the page true needs no edit, and the PR says why. A new
   feature lands with its page in the same PR: the gate refuses an entry at `page = "todo"`. **What the gate can see:** `scripts/check-feature-pages.py` reads ids from seven
   sources — the concepts glossary, the guarantee and rule catalogues, the unit-file keys, every workspace crate's
   Cargo features, the guarantees a companion registers in code, and the workspace crates. A configuration field,
   an HTTP route or an SDK verb has no id of its own, so a PR adding one passes the gate untouched: **for those the
   reviewer is the only check**, finding the feature's page through its concept or crate id, or flagging that it
   has none. The gap the rule closes is the plan's §1: the pieces of a feature were scattered across the
   reference, the guide and the runbooks, and nothing checked that one page gathered them or still agreed with
   the code.

## Where it is enforced

- `CLAUDE.md` § Verification policy — every session reads it.
- `.github/pull_request_template.md` — the enumeration, the plan-row evidence, the review link and (field 5) the
  feature page are fields.
- `RELEASING.md` § 5b — no release while a delivery row marked merged lacks its evidence.
- **Rule 5:** `scripts/check-feature-pages.py` (in `make check` through `check-positioning.sh`, and in CI) fails on
  an id from its seven sources that no registry entry maps, and on a page whose sections, links, settings, code
  items or named tests do not check out; `/adversarial-review`'s check 7 asks the reviewer whether the page is still
  true, and is the only check for a setting, route or verb; the `/doc-coverage` feature-pages pass audits pages'
  prose against the code between PRs. That pass is **operator-run**: each run audits the pages, their sources or the
  code they name changed since the last, recorded in `docs/analysis/doc-coverage.md` § Feature pages.
- **The record: the `test-coverage` CI job** (`scripts/ci-test-coverage.py`). After every test job finishes,
  it reads this run's own job logs and fails unless every test it knows of **executed** — passed or failed;
  not skipped, ignored, filtered out, or in a step that did not run. It knows a test if any log names it
  (including as skipped or ignored) or the universe lists it: the `test-universe` job (`cargo test --workspace
  --all-features -- --list`, then every workspace crate's own build without default features — the crate list
  read from `cargo metadata`, so a new crate is covered the day it joins — and `pytest --collect-only` over both
  Python test directories) and the TypeScript job (`jest --listTests` per file, and every test's title from jest's
  `--json` report, skipped ones included — `scripts/ci-jest-universe.py`, which refuses two same-titled tests in one
  file because the verbose log keys a test by its leaf title), and the **script-style suites**' cases: each
  suite's `--list` prints one `@@case-list@@ <suite>::<case>` line per case without running anything, and a run
  prints `@@case@@ <suite>::<case>` as each case starts (keyed `script <suite>::<case>`; a marker inside GitHub's
  echo of a step's source, `##[group]Run …`, is not a run). A pytest result is read from its `-v` progress line, which
pytest writes in two pieces (the id, then the verdict): other output landing between them — a stub server's
traceback on stderr (#888) — leaves the id on one line and the verdict on a later one. The parser reads an id only at a
line's start (after at most `socketserver`'s `-----` separator), holds one without a verdict for a later line that
starts with a verdict and carries `[ n%]`, and drops it at any other result, step boundary, cargo header or universe
marker; a doubtful shape is left unread, because the gate must never count a test as run that did not run (#889's
review: an id quoted in an assertion, an `-rA` summary, a skip reason holding a verdict word). A shell suite whose cases are calls (`run_demo`,
  `run_scenario`, `leg`, `run`) derives its list from them with `scripts/list-script-cases.py`, which reads the
  shell grammar and fails the listing on a call it cannot read rather than dropping it. That covers
  `scripts/test-*` (except the inventory's own mutation suite, below), `wire-check-examples.sh` (one case per
  example directory), the seven `ci_smoke.sh` suites (each demo, mode or section a case; one case where the
  suite is one dependent scenario), the LangGraph ladder (listed from the directory) and every single `cargo run
  --example` demonstration in `ci.yml`: each runs through `scripts/example-case.sh`, which prints `@@case@@
  examples::<NAME>` and runs the command unchanged (it fronts only `cargo [+toolchain] run`), and whose `--list` reads
  those calls from `ci.yml` — failing on a call it cannot read and on a `cargo run --example` it does not front. A
  wrapped example that fails to compile counts as executed: its step is red, so the run is red anyway. An example run
  from inside a script or as a process (`compare_stem_observations`, `reason_node`, `reheal_node`, `wiki_chat`,
  `three_node_demo`, `confined_fleet_node`) is not a case of its own — its suite's cases are observed, the example
  only by the static check below. The **documentation site's tools** (`docs/ext`'s pytest suite, `test-check-scene-names.py`, the
  two renderers' node suites, one case each) run in `ci.yml`'s `docs-tools` job, which lists its own pytest suite as `docs`; what
  needs a recorded run stays in `docs-prototype.yml`, which runs only for some paths and is read by no gate (#1156). The **Docker suites**
  (`cluster-suites.yml`: the 13 integration scenarios, overlay S11–S13, the ten federation legs, the
  confined-fleet phases, the stem-examples demos) run in a workflow this job never reads, so that workflow
  checks its own: before it starts Docker, each job lists its suite's cases on the host — derived from the
  runner's calls (`run.sh`, `run_federation.sh`), from the runner's scenario table (`run.py`), from the
  script's phase list (`test-confined-fleet.sh`) or from the Makefile's `STEM_DEMOS` (`make -s
  list-stem-examples`) — in a listing named for the job, and its `case-coverage` job runs `ci-test-coverage.py
  --scripts-only --require <the five jobs>` over the run's logs. Every listing is named (`@@test-universe@@
  begin <source>`) and each required one must be present and non-empty — `rust-python`, `typescript`,
  `scripts` and `docs` here, one per suite job there — so one dropped listing fails the check rather than hiding behind
  the others. It also fails if a job it does not wait for is unfinished. The exceptions file serves both
  workflows: a `script` exception is judged (used, or stale) only where its suite is listed, a Rust, Python or
  TypeScript one only in this job. Tests that never run in CI by
  design — loom's broken twins, perf smokes, the fixture regenerator, `ignore` doctest fragments — are listed
  with a reason in `scripts/test-coverage-exceptions.txt`, and an exception that matches nothing fails. On
  #541's own CI (2026-10-07): 1,950 known, 1,936 executed, 14 excepted. Its first real run found the flake
  tier skipping test binaries behind a flake (`--no-fail-fast`, below). Self-tests: `scripts/test-ci-test-coverage.py`
  (the parser), `scripts/test-ci-retest.sh` (the retry tier).
- **What the observed job cannot see**, so the static check below still matters: a test compiled under no
  feature set the universe builds — the universe lists `--all-features` and every workspace crate's own featureless
  build (#551, 2.27.0; before it, only `mycelium`'s and `mycelium-core`'s libraries). What the universe cannot
  list — a gate no build in the run satisfies, such as a root-crate test gated off `gateway` or `tls` (the root's
  dev-dependencies unify both back in), an `all(a, not(b))` gate, a `--cfg` other than the loom job's — the
  static check refuses before push since 2026-10-08: it evaluates each gate against the features the step's
  **test build** enables, dev-dependency unification included. A test that needs `gateway` or `tls` off lives in
  `mycelium-gateway-free-tests` or `mycelium-tls-free-tests`. Of the script-style suites: a step's inline commands
  (an exit code, no cases; a single `cargo run --example` demonstration is a case since 2026-10-08), a case a suite runs but does not list
  (it counts as executed — the list catches the opposite drift, a listed case that stopped running), and the scale
  suites (`scale-nightly.yml`, a self-hosted runner that is offline — V1). TypeScript
  tests are known by name since #551 (jest's `--json` report lists skipped ones too). It keys an integration
  test by file and name, not crate, so two crates' same-named tests would mask each other — the static check
  refuses that pair.
- `scripts/check-test-inventory.py` (in `make check` and CI, through `scripts/with-pyyaml.sh`) — the fast,
  **approximate** pre-push half: rule 3 checked positively from source and workflow text. It inventories every test *requirement*: per crate, the library's, each integration test's,
  each binary's and the doctests' test code under every distinct `cfg` gate (a file's `#![cfg]`, the gate on the
  `mod` that declares it, `#[cfg(all(test, feature = …))]` on a module, `#[cfg]` on a test function,
  `required-features`) — resolved to features to enable, features to leave off, and bare cfgs `RUSTFLAGS` must
  set; a cfg it cannot evaluate is uncovered, never "needs nothing". Then Python and TypeScript files (a live one
  only by a step that sets its `*_LIVE_REQUIRED` guard) and fuzz targets. A step counts only if it would run
  tests: its workflow triggers on push or pull request, it is not `if: false` or `continue-on-error`, and its
  command is not `--no-run`, `-- --list`, `-- --ignored`, or filtered past the gate (a name filter counts only if
  it provably selects the whole gate — the module's path or the one gated function's name). Exceptions go in
  `scripts/test-inventory-exceptions.txt` with a reason; there are none.
- `scripts/test-check-test-inventory.py` — the static check's own **mutation suite** (also in `make check` and
  CI): 49 edits that each leave a test unrun, every one of which the check must fail on — the round-3 ones
  asserting the exact key reported. They are the bypasses three adversarial reviews of #541 found: the first
  version refused *named* test files and was bypassed fourteen ways; the second inventoried targets but not
  library unit tests, read non-feature cfgs as "needs nothing", and counted steps that never run tests (20 of
  38 mutations passed it); the third read only a cfg directly above `#[test]` or a test `mod`, treated any
  `if:` but `false` as running, and flattened shell control flow (about 40 bypasses). The scan is now
  scope- and string-aware, follows `#[path]`, inline modules, binary roots and integration-test submodules,
  reports files it cannot reach, allow-lists step conditions, and reads manifest switches.
- `scripts/check-example-matrix.py` (in `make check` and CI; self-test `scripts/test-check-example-matrix.py`) — the
  same rule for `examples/README.md`'s **CI** column: every ✓ row needs a step of an **every-change** workflow (an
  unfiltered `pull_request` trigger) that executes it — a wrapped `cargo run --example`, a built example run as a
  program, a script a step runs (in an executing position: the program, an interpreter's script argument, `docker
  build -f`) that runs it, or a listed suite case whose suite a step reached and which takes the case as its cargo
  target; a **✓ᵖ** row needs such a site only in a **path-filtered** workflow (`cluster-suites.yml`); and every
  example CI executes needs a ✓/✓ᵖ row (or, if it has no row, a place among the README's harness binaries). It is
  derived from the workflows, the scripts their steps reach and the suites' own `--list`s, and skips heredoc bodies
  and comments; in a shell script it counts a `$(…)` only where the shell expands it (never single-quoted, a
  quote spanning lines read as one word), an array or variable only when used as a program, no branch a single
  literal condition rules out (`if false`, `if ! true`, after a literal `true` branch), no right side of `false &&`,
  nothing after a top-level `exit`, and a function body only when the function is called; in Python (parsed; an
  unparseable file is reported) only an argument vector of a process-starting call. It still reads as run — the
  unsafe direction — any other conditional or loop (nothing is evaluated), every `case` arm, code after a function
  that exits or a `return`, a function shadowing a command, a quoted `"$RUN"`, and Python control flow and scope;
  its docstring lists these and what it misses. Its
  first run found `reason_node` and `reheal_node` executed in every run under rows saying ·; the first review found
  `confined_fleet_node` ✓ only through the path-filtered Docker suites (now ✓ᵖ). It reads `paths:` itself:
  `check-test-inventory.py` still counts a path-filtered workflow as running, unchanged.
- **What the inventory found** (each now runs in CI, all passing): `mycelium-wasm-host`'s `rule_catalogue` and
  `gateway` integration tests, its provisioner's `gateway` tests and the stem's `llm` (`[[serve]]`) tests; the
  skillrunner binary's unit tests; the root and co-op doctests (one, `lock_service`'s `with_lock`, had stopped
  compiling); `mycelium-core`'s `tls`-gated unit tests (crypto-shred erasure, key extraction).
- **Live suites declare a guard.** `mycelium-py/tests/live` and `mycelium-ts/tests/live` read
  `MYCELIUM_LIVE_REQUIRED`; the reason-node suites (`test_reason.py`, `test_typed.py`, the checkpointer's
  `test_checkpointer.py`) read `MYCELIUM_REASON_LIVE_REQUIRED`. Without the variable they skip; with it and
  without the node they fail — so the step that brings up the node sets it, and the inventory checks that it
  does.
- `.github/workflows/ci.yml` — Python runs `pytest langgraph-checkpoint-mycelium/tests mycelium-py/tests`; root
  integration tests run as `--test '*'`. The switch ran eight tests no CI job had ever run (five Python files,
  three Rust integration tests) — all passed. Replacing the named lines removed seven from `ci.yml`.
- `make check-full` is a local subset of CI, not a mirror; CI's coverage is what the inventory proves.
- `.claude/commands/adversarial-review.md` — rule 4's procedure.

## Beside the rules: a reader page carries no history (2026-12-23, #1137)

Rule 5's page, and every other reader page, says what the library does now; the evidence a change carries (its issue,
its review rounds, its fail-first run, its dates, plan rows and versions) goes in the PR body, `CHANGELOG.md` (with the
upgrade notes and security fixes), a design record, the plan or this wiki. The gate is `scripts/check-no-history.py`,
whose `kind()` is the one definition of the reader-page scope and whose docstring holds the rules; it runs in
`make check` and the `documentation` CI job (`--base HEAD^1`, with a checkout two commits deep).

- **Diff mode** reads only the lines a change adds or edits, an edited line whole (since the merge base; committed, staged or not; untracked only with
  `--include-untracked`, so a shared checkout's drafts do not fail `make check`). Existing text fails only on the lines
  a change edits: the author, or the release lead, removes the history in a line they touch. Run on the last three
  release merges, it would have failed each (5–8 findings: the old `#N`, `§N` and `(2.41.0;` on the lines each release
  rewrote), which is now intended: a release removes a stamp rather than swapping `(unreleased; …)` for a version. A rename within the scope adds no
  lines; one into it from outside (or from `docs/features/`, held to less) counts whole, or a `git mv` from the wiki
  would launder history onto a guide page. File names come from `--name-status -z`, hunks from a per-file diff read
  only after its first `@@`, so a C-quoted path or an added line starting `++ ` cannot drop a file.
- **`--all`** counts the backlog per file and lists every allowance; it never fails. At its introduction: 1 159
  strict findings, 582 held report-only on `docs/features/`, 136 reported, over 302 files.
- **Strict:** issue and PR numbers (`#N`, `PR N`, `issue N`, `pull request N`, GitHub URLs; a numbering such as
  "invariants #1 and #2" is not one), dates (ISO, month and year), plan-row ids within 60 characters of plan
  vocabulary ("table row" is not plan vocabulary), a letter row ("row S") or a plan named by its file
  ("adopter-surface X3"), "review round", "seen failing first", version stamps of any major — after a preposition, in
  parentheses (`(2.45.0)`), as a subject (`2.45.0 adds`) or `unreleased`; a two-part number needs a `v`, a temporal
  preposition or a version word, so "from 0.5 to 1.0" is a quantity — ledger `§` refs (bare 2–3 digits, or in a link
  to the ledger; not `§164.312(b)`, not another document's `README.md § 13`), and relative links or code-span paths
  into the plans or the history page (an external URL is never one). **Reported:** history words.
- **Allowed version forms:** a compatibility requirement (a `> **Requires:**` / `> **Compatibility:**` block, a table
  whose header names requirements, or a version a compatibility word governs within its clause: punctuation or
  "added / landed / since / as of" breaks the clause, so "supports batching, added in 2.30" is a stamp), a
  *Scheduled change* box, an install command. `<!-- history-ok: reason -->` at a line's end, with a reason of 12
  characters or more, allows that line only.
- **Carve-outs:** `what-is-proven.md` is exempt (the evidence record); on `docs/features/` every rule only reports until
  the feature-page contract PR rewrites the template, which still asks for plan rows (`REPORT_ONLY_PREFIXES`).
- **Not built:** the "Last updated", strike-through and dated-slug rules; library rustdoc (each crate joins with its
  refresh); the `what-is-proven.md` ledger check.

## What it does not promise

That nothing is missed: an enumeration is only as complete as the grep behind it, which is why rule 1 asks for
the grep in the PR — so the reviewer of rule 4 can see what was *not* searched.

That every feature has a checked page. Rule 5's gate sees only ids from its seven sources; a configuration field,
a route or an SDK verb added without one is caught only if the reviewer notices it. The gate checks that a page's
links, settings and tests exist, not that its prose is true — that is the reviewer at the PR and the
`/doc-coverage` pass between PRs, and the pass is run by an operator, not by CI.
