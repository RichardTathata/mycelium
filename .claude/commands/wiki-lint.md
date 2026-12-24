**Boundary:** the wiki notebook (`docs/wiki/`) against the code. No reader pages.

Run a lint pass over the LLM wiki (schema `docs/wiki/AGENTS.md`) and fix what it finds. Run it once per MINOR,
over the wiki notebook only: after the release is tagged, and after the release's docs housekeeping pass
(`RELEASING.md` § 6b) where that pass runs. A MINOR tagged with no pass after it is a miss for the calibration
ledger (step 0).

**What it never edits.** Reader pages — `docs/guide/`, `docs/operations/`, `docs/features/`, the front doors
(`README.md`, `docs/guide/building-on-mycelium.md`, `docs/guide/faq.md`), `examples/README.md`, the decks and
papers. Their owners: `/doc-coverage` (reader pages and examples against the code), `scripts/check-no-history.py`
and `scripts/check-links.py` (when it lands), `/publication-lint` (the persuasion surface) and the release's
docs housekeeping pass. A drift this pass sees on a reader page is reported for its owner, not fixed here. A fix
never adds history to a reader page ("shipped in 2.x", a date, a PR or plan id); history goes to
[`dev/history.md`](../../docs/wiki/dev/history.md) or a `.log/` entry. `docs/plans/` and `docs/design/` are
neither reader pages nor the wiki: this pass sweeps their "unreleased" markers (§2) and reports what it finds to
the plan's or record's author, without editing them.

**Principles.** Every check below is read against one list,
[`docs/philosophy.md#principles`](../../docs/philosophy.md#principles). A wiki page that restates a principle
differently, or describes a mechanism that breaks one (a Layer I prefix guard presented as prevention, a
coordinator, an Individual-scope frame dropped for admission's sake), is a finding. Principle conformance is
judged here and in review; no gate checks it. Open the section first: if `## Principles` is missing from
`docs/philosophy.md`, stop and report that the pass has no list to judge against. Do not build one.

## 0. Preconditions

**The gates.** Run `make check` on the commit being linted, or cite its green CI run. Read the gate list from
three sources: the Makefile's `check` target (`make -n check`), the `run:` steps of `.github/workflows/*.yml`,
and CLAUDE.md's gate block. The Makefile alone is not enough: `make check` runs clippy and scripts but no test
suite, so every "CI runs this suite" claim can be checked only against a workflow. The gates own what they check,
and this pass does not redo it: `check-materials`, `check-front-doors` and `check-feature-pages` (through
`check-positioning.sh`), `check-example-matrix`, `check-test-inventory`, `ci-test-coverage` (the CI job
`test-coverage`), `check-kv-namespaces`, `check-sim-seams` and `check-signed-dispatch`. This pass checks only that
the wiki describes each gate truly: what it scans, what it refuses, where it runs.

**The calibration ledger.** Read [`dev/.log/lint-calibration.md`](../../docs/wiki/dev/.log/lint-calibration.md),
the miss-log: every drift a prior pass declared clean, with the sharpening it produced. A check with repeated
misses in one area needs a structural fix (a wider sweep, or a gate), not another point patch. Append to it
whenever this pass, or anything since the last (analysis, `/doc-coverage`, a review, an external review),
reveals drift a prior pass should have caught. Record a gap between passes longer than one MINOR as a miss too.

## 1. Doc-vs-code verification

For every wiki claim that cites code, confirm the code still says it.

### Ungated sweeps (no gate covers these; they stay here)

- **Lock-order table** ([`dev/concurrency/lock-order.md`](../../docs/wiki/dev/concurrency/lock-order.md)). Also
  a gate once `scripts/check-lock-order.py` lands. Grep the library crates:
  `grep -rn "Mutex<\|RwLock<" src/ mycelium-core/src/ mycelium-*/src/ --include='*.rs'` outside test modules,
  and lock-wrapping type aliases (`grep -rn "^type \|^pub type" … | grep -i "mutex\|rwlock"`), which hide a lock
  from the field grep. Match each site to a row by **name and file together**, never by name alone. An
  undeclared site is a finding. Then read the acquisition sites of every row that makes a behavioural claim
  (*held across X*, *released before Y*, *never nested with row N*, *single-flight*, *takes no lock of this
  table*): follow the call to its first lock, and diff the table's prose against its own Type column.
- **Watch-channel read-modify-write**
  ([lock-free-and-atomics](../../docs/wiki/dev/concurrency/lock-free-and-atomics.md): mutate watch state only in
  `send_modify` / `send_if_modified`). `grep -rn -A8 '\.borrow()' src/ mycelium-core/src/ mycelium-*/src/
  --include='*.rs'`, filtered to hits whose following lines `.send(` on the same sender (exclude `#[cfg(test)]`,
  `borrow_and_update` and receivers). Any hit is a finding: a read then a write in separate holds loses a
  concurrent update.
- **Identifier existence.** Also a gate once `scripts/check-identifiers.py` lands. Extract every backticked
  `snake_case` identifier with two or more underscores from every wiki page outside `.log/`
  (`grep -rhoE '\`[a-z][a-z0-9]*(_[a-z0-9]+){2,}\`' docs/wiki --include='*.md'`, minus the `.log` trees) and
  `grep -rqF` each against the tree: `src/`, every crate's `src/`, `tests/` and `examples/`, the top-level
  `tests/` and `examples/`, `scripts/`, `.github/`, `Makefile`, and the SDKs and adapters
  (`mycelium-py/`, `mycelium-ts/`, `langgraph-checkpoint-mycelium/`, `strands-session-mycelium/`). Absent from
  the tree is a finding: a renamed or deleted test, function, constant or flag. Dismiss by hand clippy lint names
  and third-party API names (`target_state_count`, `disable_recursion_limit`). Prove the sweep can say "present"
  first: run it on one identifier known to exist. Under zsh an unquoted `$TREE` is one argument, and every
  lookup then fails.
- **Closed-set claims are enumerations.** A sentence of the form *the one / the only / every / no other* on
  `runtime-invariants.md`, `lock-order.md`, `security.md` or `owner-signed-records.md` closes over a class of code
  sites: grep for every site of that class and diff. Where a page restates a code list that implements a property
  (*self-owned*, *protected*, *reserved*, *public*), diff the list against every declaration of that property in the
  code too. Example: `SELF_OWNED_SYS_PREFIXES` (`mycelium-core/src/connection.rs`) against every prefix a
  `kv_ns` doc or a `src/lib.rs` namespace row calls self-owned. A prefix declared self-owned and missing from the
  array is a code gap to report, not a page edit.

### Sweeps over the newer rules

- **Owner-signed records** ([`dev/owner-signed-records.md`](../../docs/wiki/dev/owner-signed-records.md), which
  hands this check to the lint). Every *Meets* row cites its verifying code and its forged-record test, and both
  exist and say what the row says. Every other row's Status still matches the code. Every security-bearing KV
  read (a record that decides authority, admission, cancellation, retention or audit) has a row: grep the reads of
  the `kv_ns` prefixes and `sys/` keys in `src/` and `mycelium-core/src/` and diff against the inventory. A row's
  *Not yet shown* pointer to `docs/operations/what-is-proven.md` still lands there.
- **Sim seams.** Diff [`dev/testing/replay.md`](../../docs/wiki/dev/testing/replay.md)'s statements of the rule,
  the baseline and its exceptions against `scripts/sim-seams-baseline.txt`, `scripts/check-sim-seams.sh` and the
  named exceptions in CLAUDE.md's sim-seam invariant. A file in the baseline the page says is clean, or an
  exception one side names and the other does not, is a finding.
- **Acceptor model** ([`dev/testing/acceptor-model.md`](../../docs/wiki/dev/testing/acceptor-model.md)). Diff
  every pinned state count and every test name against `mycelium-model/tests/` and `mycelium-model/src/`. These
  counts are pinned on purpose: a count the page states that the test no longer asserts is a finding. The page
  writes `584,220` and the test `584_220`: compare digits with the separators stripped
  (`grep -oE '[0-9]{1,3}(,[0-9]{3})+' <page> | tr -d ,` against
  `grep -rhoE '[0-9][0-9_]{3,}' mycelium-model/src mycelium-model/tests | tr -d _`), never the literal text.
  Counts the page says were run once by hand are checked only for their label.
- **Counted windows.** Enumerate the windows from their source of truth, not from the wiki's wording: every row
  of `docs/guide/deprecations.md`'s table whose *when* column counts before it refuses ("accepted and counted",
  "counted … refused"), with its § number and the counter names it gives. For each window, grep the wiki
  (minus `.log/`) for each counter name and for its §, and read the paragraph around each hit. Then sweep the
  wording too, across line breaks, because the wiki is hard-wrapped and a line-by-line grep misses a claim split
  over two lines:
  `find docs/wiki -name '*.md' -not -path '*/.log/*' -print0 | xargs -0 perl -0777 -ne 'while (/counted[\s\S]{0,80}?refus|refused\s+in\s+the\s+next|counter\s+first/gi) { $l = 1 + (substr($_, 0, $-[0]) =~ tr/\n//); print "$ARGV:$l\n" }'`.
  Check each claim against `deprecations.md` and the code: which release counts, which refuses, the counter's
  name, and whether the refusal has landed. A window the wiki calls open after its refusal has landed is a
  finding.
- **Verification policy.** Diff [`dev/testing/verification-policy.md`](../../docs/wiki/dev/testing/verification-policy.md)
  § *Where it is enforced* against the Makefile, CI and `.claude/commands/`: each enforcement it names exists and
  runs, and each operator-run pass it describes matches that skill's last run.
- **Routes.** Enumerate first: every `METHOD /path` the wiki names
  (`grep -rnoE '(GET|POST|DELETE|PUT|PATCH) /[A-Za-z0-9_/{}%.:*-]+' docs/wiki --include='*.md'`, minus `.log/`)
  exists in a router, `src/agent/http/mod.rs` or a companion's `mycelium-<crate>/src/http.rs`, with the same
  segment shape (a `{param}` matches one segment; a slash-bearing value needs `{*tail}`). A router that nests a
  prefix registers only the tail, so match the tail under its `nest`. Then a page that names a route states its
  public or closed status as the router declares it (`src/agent/http/mod.rs`, `src/agent/http/authz.rs`), not only
  that the route exists. A brace list of routes is a set: diff it against every router route with that prefix,
  and a companion prefix against that companion's router.
- **Cited constants and flags** on wiki pages (`MAX_KV_WRITE_BYTES`, `WIRE_VERSION` / `PREV_WIRE_VERSION`,
  defaults): read the cited file and confirm the value.
- **Gate descriptions.** Diff [`dev/testing/testing.md`](../../docs/wiki/dev/testing/testing.md)'s gate block
  against the Makefile's `check` target, the workflows' `run:` steps and CLAUDE.md's gate block. Every gate, suite
  or CI job a page names has a live `run:` line (a job a page names is a key under `jobs:` in a workflow). A page
  that lists a crate's clippy can read as if that crate's tests run: confirm a `cargo test -p <crate>` (or the
  runner's equivalent) is in a `run:` step, or the page says it is clippy only. For a step a page says builds a reduced feature
  set, confirm what it builds: `--tests` / `--all-targets` builds dev-dependencies, which unify `gateway` and
  `tls` back on (`cargo tree -e features,normal,dev --no-default-features -i mycelium`). A sentence naming which
  tests a step runs is a set: diff it against the runner's own collection (jest `--listTests`, a `--test` glob, the
  pytest directory).
- **The KV-namespace allow-list.** `check-kv-namespaces.sh` owns the table. Review only the reasons in
  `scripts/kv-namespaces-nonkeys.txt`: an entry that is in fact a KV key needs a row instead.

Numbers the wiki deliberately does not pin (test counts, dependency counts) are exempt: "run the suite for the
live total". Deliberately pinned numbers (the acceptor model's state counts, a classification line's count) are
not exempt.

## 2. Staleness and routing

- **Ingest coverage.** Check each `.log/` against `git log --oneline --since=<last lint>`: a merged PR with durable
  knowledge and no ingest entry is a stale or missing page. Each new mechanism has a home per `AGENTS.md`'s routing
  table (*Where a v3 mechanism's knowledge goes*), and a log entry.
  New mechanisms from the plans in flight (identity and lifecycle, the security, critique and engineering
  reviews, post-quantum, runtime gaps; `docs/plans/README.md`) are where this most often lapses.
- **Shipped work described as pending.** A wiki page that calls built and released work planned, pending or
  unreleased is a finding (`git tag --contains <merge sha>`). A reader page carries no "unreleased" marker at all:
  `scripts/check-no-history.py` fails a new one, and the CHANGELOG and the ledger carry it. Sweep every "unreleased" marker:
  `grep -rn -i "unreleased" docs/wiki docs/design docs/plans --include='*.md'`, minus `.log/` and
  `dev/history.md`'s dated headings, which are records. Check each against the PR it names. A wiki hit is fixed
  here; a `docs/plans/` or `docs/design/` hit is reported only.
- **History goes to `dev/history.md`.** Delivery history lives there and in `.log/`, not in reader pages, and no
  reader page links into it. A reader page carrying history is reported to `/doc-coverage` and the no-history lint.
- **The version-state line.** `wiki.md`'s version state holds the current release only, plus a pointer to
  `dev/history.md`. `RELEASING.md` § 6 names it as a release anchor; this pass holds it to the rule § 6 states for
  CLAUDE.md's *Current release* paragraph: replaced at a release, never appended to. Any edit to the hero quotes
  `docs/positioning.md` verbatim (`scripts/check-positioning.sh`).

## 3. Orphans and dead links

Every page is reachable from its folder-note chain up to `wiki.md`; every folder has its `<folder>/<folder>.md`
folder-note; every `.log/` has its `log.md`. Every relative link and `#anchor` from a wiki page resolves, and
so does every link in this skill file. Sweep inbound anchors too: when a page's headings change, grep the wiki
for links into the old heading.

`docs/wiki/dev/examples-layer-matrix.html` has no links; what drifts in it is the example names. Every `ex:"…"`
name in its data (`grep -oE 'ex:"[^"]+"' docs/wiki/dev/examples-layer-matrix.html`) appears in
`examples/README.md` § *The capability matrix*, which `check-example-matrix.py` holds to the tree. A name missing
from the README is a renamed or deleted example.

## 4. Coverage

Durable knowledge with no wiki home: recent merged work, closed plan rows, external-review findings and new
invariants in code comments, filed under the right section (`AGENTS.md`'s routing test). Not only "does the
knowledge exist somewhere", but "does the wiki cite it": an authoritative `docs/design/` decision on a subject the
wiki covers is linked from the relevant page.

- **A prose list of a manifest's set is an enumeration.** A sentence naming which bins carry
  `required-features`, which crates a feature pulls in, or which profiles a compose file has is diffed by name
  against the manifest. So is every wiki list of Cargo features (`dev/operations.md` § *Feature gates* among
  them): derive the `[features]` names from each crate's `Cargo.toml` and confirm each is named on the page or
  deliberately omitted.
- **Enumeration pages are audited by category, derived from the tree.** A re-checked count is not coverage: a
  whole category can be missing while the count is right. `dev/examples.md` cites `examples/README.md` § *The
  capability matrix*, which `check-example-matrix.py` gates; the lint checks only that the citation holds.
- **When a pass changes a count**, grep the page and its siblings for every spelling of the old one, digits and
  words.
- **UI-example contract** ([`dev/ui-example-contract.md`](../../docs/wiki/dev/ui-example-contract.md)). Enumerate
  browser examples from the tree (`grep -rl 'include_str!.*\.html' examples mycelium-*/examples`), classify every
  hit as compliant or a documented exception, and diff the hit count against the count on the contract page's
  classification line. An unclassified hit is a finding.

## Output

Fixes land in a worktree branch, staged by path, through a PR that gets an independent `/adversarial-review`
(verification policy rules 2 and 4). Write one dated `.log/YYYY-MM-DD-lint.md` entry in each section touched,
naming what was fixed. Report: findings by check, pages touched, findings handed to a reader page's owner, and
anything needing a decision (a new top-level section is never added unprompted). If a doc-vs-code finding shows
the code is wrong rather than the page, report it as a code bug; do not fix the wiki to match.

**Close the loop.** If this pass found drift a prior pass declared clean, or learned of one since, append it to
[`.log/lint-calibration.md`](../../docs/wiki/dev/.log/lint-calibration.md): the check, the drift, how it was found,
and the sharpening. Fold a concrete sharpening into the checks above. A clean pass with no misses adds no ledger
entry.
