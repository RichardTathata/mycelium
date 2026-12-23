# wiki-lint calibration ledger (the miss-log)

The framework's own report card: every drift a **prior** lint pass declared clean — or a **scope
gap** that let drift persist unnoticed — recorded with what should have caught it and the sharpening
that resulted. This is to `wiki-lint` what the calibration ledger in `ratings.md` is to
`mycelium-analysis`: it measures whether "clean" verdicts predict reality, and it is what turns a
lint from a checklist into an audit.

**Review it before every lint** (a check with repeated misses in one area needs a *structural* fix,
not another point patch). **Append to it after** every pass — or every time drift surfaces
elsewhere (analysis, doc-coverage, a code review, a support question) — that a prior lint should
have caught.

Entry format:
`- {date}: {check} declared {area} clean [prior pass] but {drift} was live (found by {what}). Sharpening: {change}.`

## Misses

- 2026-07-02: **lock-order table** declared complete, but a `parking_lot::Mutex<VecDeque>` wrapped in
  a `type SenderLog` alias (`signal.rs:134`) was undeclared — even the Run-28-extended table missed it
  (found by the 2026-07-02 lint). Sharpening: added the lock-wrapping-type-alias grep
  (`^type|^pub type … | grep -i mutex|rwlock`) to §1.
- 2026-07-02: **lock-order table** — an undeclared lock site shipped while analysis scored Concurrency
  8–9 (found by analysis Run 28; `ratings.md` ledger 2026-07-02). Sharpening: the per-field-name diff
  + the table's explicit completeness claim ("add a row per new lock field").
- 2026-07-07: **KV-namespace table** — `src/lib.rs`'s table (and the front-door reserved list, which
  only ever diffed against *it*, not code) was missing **nine** live prefixes (`svc/ log/ clog/ lock/
  prompts/ skills/ installable/ comp/ wiki/`) (found by the 2026-07-07 lint). Sharpening: grep the
  workspace for prefix *writers* and diff against the table; widened the lock-grep to `mycelium-*/src/`.
- 2026-07-07: **examples.md demo count** — the wiki carried "eleven coop demos" though the smoke had
  run twelve since 2026-07-03 (found by wiki-lint 8, "the first lint that counted"; `ratings.md`
  ledger 2026-07-07). Sharpening: count from the live source; never pin a count the wiki says it won't.
- 2026-07-11: **scope gap — guide-chapter version constants.** `09-security.md` cited wire **v10
  "(current)"** and framed the rolling window as **v10 ↔ v9** through many passes; §1's cited-constant
  check covered only the front-door docs (`building-on-mycelium`, `faq`), not guide *chapters* (found
  by `doc-coverage` run 2). Sharpening: §1 now greps every `docs/guide/*.md` chapter that pins
  `WIRE_VERSION`/`PREV_WIRE_VERSION` and diffs against `framing.rs`. **On its first exercise the
  sharpened check earned its keep** — it caught a *residual* `wire v10` in the `09-security.md`
  mermaid diagram (line 33) that `doc-coverage` run 2's prose fix had missed; fixed to v12.
- 2026-07-11: **scope gap — testing.md gate-list vs actual CI.** `dev/testing/testing.md` listed the
  *clippy* of `mycelium-core` tests (implying coverage) while the crate's whole suite was never *run*
  in CI (no `-p mycelium-core` test job); §1 spot-checked `operations.md` endpoints but never diffed
  `testing.md`'s CI-gate block against `.github/workflows` (found by the mixed-version compat work).
  Sharpening: §1 now diffs the `testing.md` CI-gate list against the workflow `run:` steps.
- 2026-07-13: **scope gap — §4 treated "the knowledge has a home" as "covered."** The earlier
  2026-07-13 lint declared coverage complete for `coordination-approaches.md` on the grounds that the
  doc *exists* (user-facing) — but never checked that the **wiki cites it**. A cross-cutting decision
  the three companions all embody was reachable from guide/operations/design docs yet invisible from
  the wiki's own companions synthesis, contradicting the wiki's "code is canon, the wiki cites it"
  contract (found by the 2nd 2026-07-13 lint). Sharpening: §4 now asks not just "does durable knowledge
  have a home?" but "does the **wiki** cite that home?" — a new authoritative `docs/design/` decision
  the wiki's subject matter embodies must be linked from the relevant wiki page/folder-note, not merely
  exist elsewhere. Folded into the skill's §4.
- 2026-07-14: **scope gap — `examples.md` audited by count, not by category.** The examples-page checks
  had focused on the pinned *coop demo count* (the 2026-07-07 "eleven"→"twelve" miss) and never
  verified the page enumerates every example **category**. So the whole **visual-showcase** category
  (`conway`, `conway-gpu`) was absent from `dev/examples.md` for many passes, and this session's four
  new `*_viz` showcases had no home either (found by this lint after the showcase examples were added).
  Sharpening: §4/§1 examples-page check now verifies **category completeness** — starter · coop · AFN ·
  a2a · integration · **visual-showcases** — a whole category missing is a coverage finding, not just a
  wrong count. Fixed: added the *Visual showcases* bullet to `examples.md`.
- 2026-07-15: **the by-category check's own list was incomplete — a hardcoded category set is the
  same bug one level up.** The 2026-07-14 sharpening pinned the category list to `starter · coop · AFN
  · a2a · integration · visual-showcases`, so lints 3–4 applied it and declared the enumeration
  complete while **three whole categories were absent** from `dev/examples.md`: **Guardrails**
  (`mycelium-guardrails/examples/`), **Reasoning / LangGraph** (`mycelium-reason/examples/` + the Rust
  reason nodes the FAQ now cites), and the **Wiki companion** (`mycelium-wiki/examples/wiki_chat.rs`) —
  plus the **Skills / community** cluster as its own category. Found by a **user question** ("no
  examples for viewing audit or guardrails?") that triggered a workspace-wide example sweep. Root cause
  is identical to the count-vs-category miss, just one level up: a *fixed enumeration* (of categories,
  as before of counts) drifts the moment the tree grows past it — every companion crate's `examples/`
  was outside the scope the audit ever swept. **Sharpening (structural):** the category set must be
  **derived from the tree**, not hardcoded — enumerate `find . -path '*/examples/*.rs'` across **all**
  crates (not just `examples/` + coop) and diff the resulting categories against the page. And the
  durable fix for the recurrence: `dev/examples.md` should **cite `examples/README.md` § The suites**
  (the front-door index, now workspace-complete) as the canonical list, so the wiki synthesizes rather
  than maintains a parallel enumeration that silently falls behind. Folded into §4. Fixed: added the
  four missing category bullets to `examples.md`.
- 2026-07-15: **README section renames broke inbound `#anchor` links silently — twice in one restructure.**
  The capability-matrix restructure renamed `examples/README.md` sections (`Start here`/`The suites`/`Find
  one by layer` → `The capability matrix`/`The worlds`, plus `#ops-console`, `#research-artifacts`). Two
  cross-repo links that pointed *into* the old headings broke: `ui-example-contract.md` → `#find-one-by-layer`
  (fixed inline during the matrix commit) and `docs/guide/09-security.md` → `#the-suites` (shipped in the
  matrix commit; caught by *this* lint's §3). §3's dead-link check historically swept **outbound** links
  from the front-door docs (faq/building-on) but never **inbound** `README.md#anchor` links from the guide
  and wiki, so a heading rename in a heavily-linked front-door doc broke them with no check watching.
  **Sharpening (structural):** §3 now sweeps **inbound anchor links** — `grep -rnoE
  "examples/README\.md#[a-z-]+"` (and the same for any front-door doc whose headings changed) across
  `docs/` + crate READMEs, and confirms each `#anchor` still matches a live heading. Folded into §3. Fixed:
  repointed `09-security.md` → `#ops-console`.
- 2026-07-15: **UI-contract check verified a *known list*, never reconciled against the full tree-derived
  grep — so `ops_console` sat unclassified.** The §4 UI-example-contract check enumerates browser examples
  as `grep -rl 'include_str!.*\.html' examples` and had been verifying the 9 showcases + naming 2
  exceptions (`conway-gpu`, `three_node_demo`). But `examples/ops_console.rs` also `include_str!`s an
  `.html` — it matched the grep every pass — and was neither in the compliant-9 nor the exception list: it
  was silently skipped because it "obviously isn't a showcase." That is the count-vs-category bug again in
  a new place — the check trusted a curated list instead of reconciling every grep hit. Found when
  `ops_console`'s move to its own directory (2026-07-15) made me re-run the raw enumeration. `ops_console`
  is legitimately an **exception** — it is the *console itself*, the consumer/observer of `ui/viz`, not a
  showcase that advertises it, so rules 2 & 4 don't apply. **Sharpening (structural):** the check now
  requires **classifying every `include_str! html` hit** as *compliant* or *documented-exception* — an
  unclassified hit is itself a finding. Folded into §4 + the contract doc's Lint section. Fixed: added
  `ops_console` to the exceptions in `ui-example-contract.md`.
- 2026-07-20: **CI-gate list check was applied optimistically — three of the eight block commands had
  no live `run:` line.** `testing.md`'s "the full CI gate (for reference) is:" block lists
  `cargo test --lib --features compliance` (WS1 RBAC/WS2 audit/WS4 OIDC/WS5 rotation — **never** in any
  workflow, main crate), `cargo test --lib --no-default-features --features gateway` (consensus-free
  embed — never in any workflow), and `cargo clippy -p mycelium-core --lib --tests` (exists only inside
  a ci.yml *comment* since 979f8d6, 2026-07-11). All three ARE in `make check`, so local green masked
  the gap — the exact make-check-vs-CI family ingested 2026-07-16. The 2026-07-11 sharpening (diff the
  block against workflow `run:` steps) existed through the 2026-07-13/14/15 passes yet none flagged it
  (found by the 2026-07-20 lint delegating the diff to a fresh-eyes sweep that string-matched every
  command). Sharpening: the diff must match each command's *distinguishing flag set* against live
  `run:` lines **and the scripts they invoke** (`ci-retest.sh` args count; a workflow comment does
  not; a similar step on a different crate — `-p mycelium-guardrails --features compliance` — does
  not). Escalated as a **CI gap (code bug)**, per the report-don't-paper-over rule, not patched into
  the page.
- 2026-07-20: **KV-namespace table check missed two live prefixes — the 2026-07-07 nine-prefix family
  recurring.** `facts/{node}/{field}` (agentfacts per-field CRDT, live since the companion shipped) and
  `manifest/…` (the `mesh_manifest::manifest_keys` public module) were absent from BOTH the `src/lib.rs`
  ownership table and the guide's reserved list through every pass since 2026-07-07 (found by the
  2026-07-20 lint's fresh-eyes workspace sweep). Root cause: the 2026-07-07 sharpening greps
  `format!("…/` writer literals — but agentfacts writes through a helper built on a `FACTS_PREFIX`
  constant, and `manifest/` is defined as a public keys module whose writers are *application* code
  (the shipped example), so neither surfaced as a raw key literal. Sharpening: the sweep must also
  grep prefix **constants** (`grep -rnE '(PREFIX|_NS)[: ].*&str.*"[a-z-]+/"'`) and public `*_keys`
  modules across all crates — a namespace is reserved by its *definition*, not only by an in-crate
  writer. Fixed: both rows added to `src/lib.rs` + the guide; `sys/health` / `sys/rate` / `sys/role`
  subkey rows added while there.
- 2026-07-26: **scope gap — §1 front-door check never verified the install/dependency snippet resolves
  to *this* crate.** `building-on-mycelium.md` §1 told adopters `mycelium = "2"` / `mycelium-core = "2"`
  — crates.io *version* deps that resolve against an **unrelated, dormant 2019 project** of the same
  name (`gitlab.com/matthew.bradford/myceliumdds`, 0.1.1), not this crate; a fresh `cargo add mycelium`
  pulls the wrong code or fails. §1's front-door check verified `WIRE_VERSION`, the 8 sub-handles, the
  feature flags, and the reserved-prefix list — but never that the **dependency line itself points at
  this project** — so it declared the doc clean through every pass. Found by a user question about
  publishing v2.3 to crates.io, which surfaced the name collision. Root cause is the same family as the
  KV-namespace "reserved by *definition*, not by writer" miss (2026-07-20): a documented *fact about the
  outside world* the check never cross-verified against reality. **Sharpening:** §1's front-door check
  now verifies any dependency/install snippet — a bare crates.io `name = "x"` dep for a crate name this
  project does not own on crates.io is a finding; the supported form is the `git =`/`tag =` dep. Fixed:
  building-on §1 rewritten to git-tag deps + a why-not-crates.io note (commit 4ecc1aa); the constraint
  now has a wiki home on `companions.md` + `history.md` (2026-07-26).
- 2026-09-04: **§1 watch-RMW sweep — a "known false positive" note that covered one shape hid two
  others.** The 2026-07-21 first run recorded "one known false-positive shape (receiver-borrow relay,
  `capability_handle.rs`)" and every later pass (07-24, 07-26, 08-16) reported the sweep clean "in the
  delta" — but the file has *three* hits, and two are the *sender*-borrow compare-then-send shape
  (`*tx.borrow() == next` → `tx.send(next)`) the rule is literally about. Not a bug (the value is
  independent of the read), but never classified. Sharpening: the sweep classifies *every* hit by
  shape, in the log, each pass — "clean in the delta" is not a classification; and compare-then-send
  is written as `send_if_modified` (done for `watch_wiring`/`watch_demand`) so hits are zero, not
  "known".
- 2026-09-04: **§1 KV-namespace table — third miss.** `audit/{ts}/{node}` (SkillRunner's plain audit
  trail, `src/bin/skillrunner/audit.rs`, the `not(compliance)` path) was absent from `src/lib.rs` and
  the guide through every pass since 2026-07-07 although it is a raw `format!("audit/…")` writer the
  2026-07-07 sharpening's grep matches — under `src/bin/`, which the sweeps' `src/` glob covers but
  no pass ever *listed* the `src/bin` hits separately, so the skillrunner writer was skimmed past as
  "the compliance audit row". Also: `building-on` keeps the reserved prefixes in **two** forms (a
  table-ish list at §KV keys and a bullet in the copy-paste block); the 2026-07-20 fix updated one.
  Sharpening: the front-door check diffs *every* occurrence of the reserved list (grep the prefix
  set, not the first match); the namespace sweep prints hits grouped by crate incl. `src/bin`.
- 2026-09-04: **§3 dead-link sweep declared `wiki.md` clean with two dead links in it** (added
  2026-07-24 with one `../` too many; passes 07-24, 07-26, 08-16 all reported "dead links: none").
  The prior sweeps resolved links from section pages; the front door itself was either skipped or
  resolved relative to `docs/` rather than the file. Sharpening: the sweep script resolves every link
  relative to *its own file's directory* and includes `wiki.md` and the front-door guide docs in the
  same pass (this pass's script does; keep it — it is in the log).
- 2026-09-05: **§1 front-door reserved-prefix list — "two lists, one updated", third time.** The
  2026-09-04 pass fixed `audit/` into `building-on`'s *bullet* form (line ~142) and declared both forms
  reconciled, but the *blockquote* form (line ~72, the one adopters read first) still lacked `audit/`
  (found by this pass diffing the `src/lib.rs` prefix set against **each** occurrence separately). The
  2026-09-04 sharpening said "diff every occurrence" but was applied by eye. Sharpening (mechanical):
  extract the lib.rs set (`grep -oE '^//! \| \`[a-z_-]+/' src/lib.rs`), then for each list occurrence in
  `building-on` (`grep -n 'grp/' docs/guide/building-on-mycelium.md` finds them all) print the prefixes
  the lib.rs set has that the occurrence lacks — a non-empty diff on *any* occurrence is the finding.
  Companion prefixes may live in the blockquote's second paragraph ("Companion claims"); core ones must
  be in the first. Fixed: `audit/` added to the blockquote.
- 2026-09-05: **§3 dead-link sweep — scope gap: guide chapters outside the two front-door docs.** The
  same-day lint declared "0 dead, 0 orphans" over `docs/wiki/**` + `faq` + `building-on`, but
  `docs/guide/cookbook.md` carried `README.md#which-crate--mycelium-vs-mycelium-core` pointing at
  `docs/guide/README.md` (no such heading — it lives in the repo-root `README.md`) since the 2026-07-13
  anchor-checker commit. Found by doc-coverage run 16's link check over the pages it touched.
  Sharpening: §3's script sweeps **every** `docs/guide/*.md` and `docs/operations/*.md` (not only the
  wiki + two front doors), with anchor resolution, each pass — the guide is where cross-links break.
- 2026-09-06: **§1 endpoint check — scope gap: URLs the *runbooks* tell operators to call.**
  `docs/operations/diagnostics.md` and `metrics.md` said `GET /consensus/lock/{name}` since 2026-07-10
  (`c9f9ab6`); the route is `/consensus/{slot}`, which matches **one** path segment, and a lock's slot is
  `lock/{name}` — the literal URL 404s and only `lock%2F{name}` reaches the handler. A must-work
  violation through every lint since, because the endpoint check diffed `dev/operations.md` only. Found by
  this pass sweeping route mentions across `docs/operations/` and confirmed by a probe test (kept, and flipped
  the same day when the route became a path-tail capture — `regression_consensus_slot_route_accepts_hierarchical_slots`).
  Sharpening (folded into §1):
  sweep every `GET|POST|DELETE /…` an operations runbook or guide chapter names against the literals in
  `src/agent/http.rs`, and check the **segment shape** — a `{param}` pattern never matches a slash-bearing
  value. Also added, no miss behind it: the front-door install snippet's `tag = "…"` pins are diffed against
  the newest tag per line (the reason pin sat at 0.6.0 with 0.6.2 current).
- 2026-09-24: **§3 dead-link sweep — scope gap: `.log/` entries were never swept.** Two ingest
  entries written 2026-09-22 linked `testing/testing.md` from `dev/.log/`, resolving to
  `dev/.log/testing/testing.md`. This is the **same one-`../`-too-many shape as the 2026-09-04
  entry**, in a directory that entry's sharpening did not reach: the fix then was "resolve every
  link relative to its own file's directory *and include `wiki.md` + the front-door guide docs*",
  which enumerated the pages a reader browses and quietly excluded the logs. No prior pass declared
  these clean (the last lint was 2026-09-06, the links landed 09-22), so this is a scope gap rather
  than a miss — but it is the *second* time the same breakage shape survived a sharpening aimed at
  it. Sharpening: §3 walks **every `.md` under the swept roots, `.log/` included** — the ingest
  entries are the most-written and least-read files in the wiki, which is exactly where a link rots
  unseen. (This pass's script does; it is in the log.)
- 2026-09-24: **§1 enumeration check — a new detector's gauge reached three docs and missed the
  one that enumerates them.** P10 shipped the same day with a `diagnostics.md` recipe, a
  `metrics.md` row and a wiki detector table row, while `dev/operations.md` — the page that
  *enumerates* the `/stats` and `/metrics` detector gauges — still listed P1, P6, P2, P3, P4 and
  not P10. Found by this pass grepping the enumeration rather than the new docs. It is the
  **"audit by category, not by count"** rule applied to gauges rather than examples: the list was
  not wrong about anything it contained, it was simply short one member, which no count would
  reveal. Sharpening: when a check adds an observable (gauge, `/stats` field, route, feature),
  diff the observable set in **code** against every page that *enumerates* it — `dev/operations.md`
  for `/stats` + `/metrics`, `metrics.md` for the Prometheus names — not merely against the page
  that *describes* the new thing.
- 2026-09-24: **§2 staleness — a shipped capability still described as unshipped in the
  shared-responsibility matrix.** `operations/shared-responsibility-matrix.md` said *"TLS on the
  federation edge itself is not shipped"* after v2.13.0 shipped exactly that (pinned SPKI,
  2026-09-23). The release's own docs pass updated the runbook, the guide chapter and the design
  record — and not the matrix, which is the document an adopter reads to decide what they must
  provide themselves, i.e. the highest-stakes place for that particular sentence. Sharpening: the
  staleness check greps the matrix specifically for "not shipped" / "not provided" / "you must"
  claims against the release's changed surfaces, because it is the one page whose *whole content*
  is claims about what does and does not exist.
- 2026-09-24: **§1 scope gap — `docs/plans/` was never a swept root.** The plan of record's §10.2
  called `require_identity_proofs` *default-off* hours after the default was flipped, and the same
  day's lint pass did not look: it swept `docs/wiki`, `guide`, `operations` and `design`, which are
  the roots habit supplies. But `plans/` **restates code facts** exactly as the front-door docs do
  (it is the document a session reads to decide what to work on next), so it drifts the same way and
  is read earlier. Found by a user asking *"is v3 delivered?"* — a question the sweep should have
  been able to answer without a human noticing the stale parenthetical. Sharpening: `docs/plans/` is
  a swept root for §1 and §2, with the *plan of record* checked specifically against the release's
  changed defaults and surfaces. (The specific drift resolved itself — #368 was reverted the next
  day, making *default-off* right again. The scope gap did not; see the last entry.)
- 2026-09-24 (full pass): **§1 front-door reserved-prefix list — the FOURTH occurrence, now a gate.**
  Both lists in `building-on-mycelium.md` were missing **all four v3 prefixes** (`knowledge/`,
  `mandate/`, `rights/`, `cn/`), and the blockquote was additionally missing seven older companion
  ones. The plan's §7 *required* both front-door lists to be updated at each item's PR 1; that was
  not done for any of the four. Prior sharpenings (2026-09-04, 2026-09-05) both said "diff **every**
  occurrence, mechanically" — and the drift shipped anyway, **because nothing ran the diff**. A check
  that depends on somebody remembering to run it has the same failure mode as the thing it checks.
  Sharpening (structural, not another point patch): the diff is now a **gate** —
  `scripts/check-kv-namespaces.sh` extracts the `src/lib.rs` prefix set and requires each prefix to
  appear **twice** in the front door (once per list), and `make check` already runs that script.
  Verified by planting a single removed prefix: it fails with the prefix named, and **exits 1**.
- 2026-09-24 (full pass): **§1 front-door install snippet — pointing at the wrong GitHub account for
  ~two months.** `building-on-mycelium.md`'s copy-paste block used
  `github.com/RichardEko/mycelium`; the repository moved to `RichardTathata` around 2026-07-31. It
  survives today only on GitHub's rename redirect — and an abandoned account name that someone else
  can later claim is a supply-chain hazard, not a cosmetic error. The same block pinned `tag =
  "v2.4.4"`, **nine releases stale** (the 2026-09-06 sharpening added the pin check; no pass had run
  since). Sharpening: the front-door check diffs the install block's **host** against
  `git remote get-url origin`, not only its tags — a pin can be current and still point at the wrong
  repository. Also fixed two issue/PR permalinks in guide 14 carrying the old account.
- 2026-09-24 (same pass, self-inflicted): **§1 verified a claim against a HEAD the post-merge gates
  had not passed.** The pass corrected the plan's stale *default-off* parenthetical by reading
  `config.rs` at `main` and writing "default-on since 2026-09-24" into the plan — settled prose,
  present tense. The flip was reverted the next day (#372) when the Docker suite split a leader
  election, so the "fix" was drift within hours, and the *prior* wording would have been right again
  by the time it merged. The check was not wrong about the code; it was wrong about the code's
  standing. Sharpening: §1 confirms code, but a claim about a **default or a behaviour changed on an
  unreleased commit** is recorded with its status — *flipped on <date>, unreleased* — not as settled
  fact, until a release or the post-merge suites carry it. The signal is cheap to get: `git tag
  --contains <commit>` empty, or a `[Unreleased]` CHANGELOG entry, means the claim is provisional.
  The general form, which is the part worth keeping: **a lint pass inherits the confidence of the
  gate that last ran, and `make check` is not the gate for a cross-process default.**
- 2026-09-26 (full pass): **§1 named regression gates — a test's pre-rename name on a live page for
  six days, through a pass that declared §1 clean.** `history.md` cited
  `a_replayed_write_does_not_touch_the_disk`; v2.9.1 (#323, 2026-09-20) renamed it to
  `a_replayed_write_reperforms_the_effect_it_recorded` *because* the old name described a claim the
  fixed test no longer made. The 2026-09-24 pass did not see it because the check had no enumeration:
  "every test cited by name" was verified for whichever names the linter happened to look for.
  Sharpening (structural): the check is now a **mechanical sweep** — every backticked snake_case
  identifier on every non-`.log` wiki page, grepped against the whole tree; absent = finding. Run this
  pass, it found exactly one live-page miss and correctly ignored the dated `.log` citations.
- 2026-09-26 (full pass): **§4 UI-example contract — two compliant browser examples unclassified
  through a pass that ran the enumeration.** `control_envelope_viz` (added 2026-09-18) and
  `coordination_viz` (2026-09-24) were absent from the contract page's classification line, whose
  count still said 12 while the tree said 14. The 2026-07-15 sharpening said "classify every hit";
  the 09-24 pass ran the grep and did not reconcile the result against the page. Sharpening: the
  classification line pins the **hit count**, and the pass diffs that number before anything else — a
  count that moved is a hit nobody classified.
- 2026-09-26 (full pass): **§1 front-door pin one release behind within hours — a release-runbook
  gap, not a lint gap.** `building-on-mycelium.md` pinned `v2.15.0` the morning v2.15.1 was cut,
  because `RELEASING.md` §6's anchor list did not name the install snippet; the 2026-09-06 lint
  sharpening made the pin *checkable* but left it dependent on a lint running after every release.
  Sharpening: the pin is a release anchor in §6, and the lint check records a stale pin as *two*
  findings (the doc, and the release step that skipped it).
- 2026-09-26 (same pass): **§1 endpoint check — a diagram label that names a route which does not
  exist** (`POST /invoke`, guide 05's sequence diagram; the community example drives the orchestrator
  with `rpc_call("skill.invoke", …)`). Not a prior miss — the URL sweep is new since 09-06 and this is
  the first pass to include guide *diagrams* in its grep — but recorded because a mermaid label is
  exactly the place a reader treats as documentation and a linter treats as decoration. No
  sharpening beyond the note: the sweep already covers it; keep it covering it.

- 2026-10-02 (full pass): **§4 enumeration — a prose list of a manifest's set, stale for twelve weeks
  through five passes.** `testing.md` § *Coop demos: wasm is opt-in* said *"Four bins need it"* and named
  them, from 2026-07-07; `reheal_deploy` was wasm-gated the next day (#136), the two `*_viz` showcases on
  07-15, `stem_driver` on 09-30 — nine by the manifest. Every pass since checked that page's *CI-gate*
  list against the workflows and none diffed this sentence against `examples/coop/Cargo.toml`, because
  the enumeration rule was scoped to *enumeration pages*, not to a sentence enumerating inside a
  non-enumeration page. Found by reading the paragraph while checking the stem suite's coverage.
  Sharpening (folded into §4): a prose list of a manifest's set is an enumeration; derive it from the
  manifest and diff the names.

- 2026-10-06 (full pass): **§1 CI-gate list — a step's spelling checked, its feature set not.** `testing.md`
  said the CI "Gateway-free build" and "WASM host" jobs run the `--no-default-features` build that catches
  feature-gated dead code. The gateway-free job lints with `--lib --bins --tests` and checks with
  `--all-targets`; a test target builds dev-dependencies, and `mycelium-tuple-space` (`gateway`) and
  `mycelium-effects` (`envelope` → `gateway` + `tls`) unify both features back on — `cargo tree -e
  features,normal,dev --no-default-features -i mycelium` shows `gateway` and `tls` enabled. The WASM host job
  lints only its own crate. So no CI step lints a gateway-free `mycelium` library; only local `make check`
  does. Every pass since 2026-07-11 diffed the page's gate lines against `run:` lines by text and declared
  them covered. Found by R8 (2026-10-05), whose in-crate gateway-free witnesses "passed" 824 tests without
  compiling. Sharpening (folded into §1): for a step described as a reduced feature set, verify the set it
  builds, not the flags it is spelled with.
- 2026-10-06 (same pass): **§1 front door — a feature list checked for existence, not completeness.**
  `building-on-mycelium.md`'s *Feature choice* named `default`, `tls`, `metrics`, `a2a` and never
  `compliance` — the build that enforces token tables, OIDC and the audit trail, which a build without it
  refuses at start since 2.18.1 — nor `llm`, `otel`, `sim`. The check read "the `Cargo.toml` feature
  flags" and confirmed the named ones existed. Sharpening (folded into §1): derive the manifest's feature
  set and account for every name.
- 2026-10-06 (same pass): **§4 manifest prose list — the 2026-10-02 fix reintroduced an imprecision.** The
  repaired sentence said "`provisioning`, `catalog`, `mcp_toolgrowth` and their `*_viz` variants";
  `mcp_toolgrowth` has none, so it implied a bin the manifest lacks (eight gated, not nine). No new
  sharpening — the 10-02 rule (derive the names, diff them) catches it when the diff is by name rather
  than by reading the sentence; this pass did that.

- 2026-10-07 (full pass): **§1 endpoint list — a brace-expanded route list checked for existence, not
  completeness.** `operations.md`'s governance line read `POST /gateway/govern/{timing,tuning,membership}` from
  2026-07-07; `/gateway/govern/profile` joined the router on 2026-09-18 (#289) and stayed off the list through five
  passes (09-24, 09-26, 10-02, 10-03, 10-06), each of which expanded the braces and confirmed every *named* route
  existed. #549 then added `topology-override`. Found because this pass diffed the list against the router's routes
  under the same prefix while ingesting #549. Sharpening (folded into §1's endpoint bullet): a `{a,b,c}` route list
  is an enumeration — diff its members against every router literal sharing the prefix, the same rule the 2026-10-02
  entry gave prose lists of a manifest. The same diff found the profile route writes no audit record while the
  runbook says every governance POST does (reported as a code gap, not fixed in the docs).
- 2026-10-07 (same pass): **§1 CI-gate list — a sentence naming which test files a CI step runs, stale twice
  over.** `testing.md` said CI's `jest` ran "the node-free `auth.test.ts`; the live suite self-skips". Seven more
  node-free files joined from 2026-09-05 (`commit_result.test.ts`, the same day) to 2026-10-05, and since #526
  (2026-10-05) the live suite runs against a started node with `MYCELIUM_LIVE_REQUIRED` — the 10-06 pass ran a day
  after that and diffed only the page's gate *block* against `run:` lines, not this prose. Sharpening (folded into
  §1's CI-gate bullet): prose that names which tests a step runs is an enumeration of a directory — diff it against
  the runner's own collection (`testMatch` / `jest --listTests`, `--test '*'`, a pytest directory), and read every
  sentence about CI on the testing pages, not only the fenced block.
- 2026-10-07 (same pass): **§4 enumeration — a coop demo missing from the suite's list for fifteen days.**
  `procurement_authority` (the AE gallery row, #348, 2026-09-22) is a coop bin and `ci_smoke.sh`'s thirteenth
  demo; `examples.md` still said fourteen demos (twelve CI) without it, and `testing.md` "12 multi-node demos",
  through five passes. The 2026-07-14/15 sharpenings derive *categories* from the tree, and this demo sat in an
  existing category, so a category diff could not see it. Found by checking the pinned count while fixing the jest
  sentence. Sharpening (folded into §4): for a page that enumerates a suite, diff the **names** against the
  runner (`run_demo` lines in `ci_smoke.sh`, the `[[bin]]` names) — the category check and the name check catch
  different misses.
- 2026-10-07 (same pass): **§2 staleness — an "unreleased" marker outlived its release.** `security.md` (#543) and
  `companions.md` (#542) still said "unreleased on `main`" after v2.26.0 shipped both; §2 compared `.log` dates to
  merged PRs and never asked whether a marker's PR was in a tag. Sharpening (folded into §2): every "unreleased"
  marker is checked with `git tag --contains` against the PR it names.

- 2026-10-09 (full pass): **§4 enumeration — a count fixed in one sentence and not its sibling.** The 10-07 pass
  added `procurement_authority` and changed `examples.md`'s coop count from fourteen to fifteen in the suite
  paragraph, but the showcase paragraph still read "the four coop `*_viz` bins are *additional* to the fourteen
  above". Found by sweeping every spelled-out demo count on the page. Sharpening (folded into §4): when a pass
  changes a count, grep for every spelling of the old count — digits and words — on the page and its siblings.
- 2026-10-09 (same pass, a tooling miss, not a drift): **§1's identifier sweep reported all 265 identifiers
  missing.** The shell was zsh, which does not word-split an unquoted variable, so the path list reached `grep` as
  one nonexistent path and every lookup exited 2; a second attempt failed on zsh's glob rules. Caught because the
  result was implausible, before any page was "fixed" to match. Sharpening (folded into §1): run the sweep on a
  known-present identifier first; the pass now uses a Python sweep (`os.walk`, substring match).
- 2026-10-09: **lock-order table** declared complete "workspace-wide" [2026-10-06 lint, 2026-10-09 lint] but
  `examples/coop` — a workspace member — holds seven untabled locks (four `Arc<Mutex<VizState>>`, two
  `tokio::sync::Mutex<HashMap<…>>`, one `Arc<std::sync::Mutex<…>>` in `mcp_toolgrowth.rs` written `Mutex::new`, which
  a `Mutex<` grep misses — the first count was six for that reason), and §1's sweep greps no `examples/` path (found by the 360 review). Sharpening:
  the claim is **scoped**, not the sweep extended — "workspace-wide" now means the library crates on the page, in
  CLAUDE.md and on the proof page; demo state is outside the claim and outside the lint by statement.


- 2026-10-10 (full pass, with the 360 review's findings): **§1 lock-order table — a row's behavioural claim never
  checked, false since the row was written.** Row 17 said `OidcVerifier::cache`'s write guard is *deliberately held
  across the JWKS fetch so refresh is single-flight*, and justified the one sanctioned `tokio::sync` lock with it;
  `cached_keys` (`src/agent/oidc.rs:178-196`) has fetched before taking the guard since WS4 (`6baa0521`). Every
  lock-order pass since the wiki was adopted diffed the table's *field names* against the grep and declared it
  complete; none read an acquisition site. The same paragraph's scope notes contradicted the table itself ("every
  companion lock is a `parking_lot` leaf" beside `std::sync` rows 20–23 and 32–36; "`tokio::sync` banned except row
  17" beside row 37's `tokio::sync::Mutex`). Found by the 360 review (2026-10-09); confirmed and fixed this pass —
  the page was wrong, not the code (nothing relies on single-flight for correctness; whether to add it is a design
  decision, reported). Sharpening (folded into §1): a row that makes a behavioural claim — *held across X*,
  *released before Y*, *never nested with row N*, *single-flight* — is checked at its acquisition sites, and the
  table's prose (flavour, sanctioned exceptions) is diffed against the table's own Type column.
- 2026-10-10 (same): **§1 lock-order completeness — `examples/coop` outside the sweep.** Seven demo locks the
  "full workspace" claim covered and no grep reached (the 360 review). Recorded by #582's own ledger entry (pending
  merge), which scopes the claim rather than extending the sweep; not duplicated here.
- 2026-10-10 (same): **§1 — a closed-set claim on an invariants page, never enumerated.** `runtime-invariants.md`
  called #162's self-target drop *"the one legitimate termination"* while `mycelium-core/src/connection.rs` drops a
  removed member's frames (`is_node_removed` / `is_hash_removed`, four sites) since C5 (#421, 2026-09-26) — through
  five passes (10-02 → 10-09) whose identifier sweep found every name on the page present. A sentence of the form
  *the one / the only / every / no other* is an enumeration of code sites, and nothing diffed it. Found by the 360
  review; fixed in #582 (pending merge). Sharpening (folded into §1): for each closed-set claim on
  `runtime-invariants.md`, `lock-order.md` and `security.md`, grep the code for every site of the class it closes
  over and diff.
- 2026-10-10 (same, a scope gap rather than a miss): **§1 — a page checked against a code list, the list never
  checked against the code's own ownership claims.** `security.md` names the five `SELF_OWNED_SYS_PREFIXES` exactly
  as `mycelium-core/src/connection.rs:30` does, so every pass called it accurate; but `kv_ns::CONSENSUS_ACCEPTED`'s
  doc (`signal.rs`) calls `sys/consensus-accepted/{node}/{slot}` *strictly self-owned* and the tripwire does not
  watch it. The page is right about the code and the code is short of its own contract — reported as a code gap,
  not patched into the page. Sharpening (folded into §1): where a page restates a code list that implements a
  property (self-owned, protected, reserved), diff the list against every declaration of that property in the code
  as well (`grep -n "self-owned" mycelium-core/src/signal.rs`).
- 2026-10-10: **§1 KV-namespace table — the fifth miss in one area: four governor keys absent since June.**
  `sys/config/{param}` (`ClusterTuner`, 2026-06-18), `sys/govern/timing`, `sys/govern/fleet` and
  `sys/govern/membership/{group}` (the governors, 2026-06-18 → 21) had no row in `src/lib.rs`, through every pass
  since the 2026-07-07 prefix diff — the 10-09 pass counted only `kv_ns` and `consensus_ns` constants, and the
  07-20 sharpening's `(PREFIX|_NS)` grep catches two of the four (`TIMING_INTENT_KEY` and `GOVERN_FLEET_KEY` are
  `_KEY`). Found by this pass deriving every `const …: &str = "seg/…"` in production code across all crates.
  Sharpening (structural, folded into §1): the sweep enumerates **every** slash-bearing `&str` constant and
  `format!("seg/…")` key in production code and classifies each — a KV row, or a replay-seam stream / channel /
  schema tag (`ae/journal`, `knowledge/records`, `mycelium.*/1`) that is not a key; an unclassified constant is
  the finding. Five misses in one area say this belongs in `scripts/check-kv-namespaces.sh` as a gate with a
  non-key allow-list, as the front-door half became one on 2026-09-24 — recorded as a user decision.
- 2026-10-10: **§1 feature set — the 10-06 sharpening applied to one page of two.** `dev/operations.md` § Feature
  gates enumerates the manifest's features and omitted `sim` (added 2.8.0) while saying which test-only features it
  left out deliberately. The 10-06 rule ("derive the `[features]` set, account for every name") was written for
  `building-on-mycelium.md` and run only there. Sharpening (folded into §1): every page that enumerates the
  feature set is diffed — `building-on-mycelium.md` and `dev/operations.md` today.
- 2026-10-10: **§1 brace-listed routes — a companion router outside the set diff.** `companions.md`'s
  `/gateway/reason/{blob,trace,route}` omitted the OpenAI façade `/gateway/reason/v1/{chat/completions,models}`
  (0.6.0, 2026-09-04), through the 10-07 and 10-09 passes that diffed brace lists against `src/agent/http.rs` only.
  Sharpening (folded into §1): a brace list under a companion prefix is diffed against that companion's router
  (`mycelium-reason/src/http.rs`, `mycelium-wiki/src/http.rs`, …).
- 2026-10-10: **§2 "unreleased" sweep — `docs/plans/` not in its roots.** `boundary-h-closure.md` called C2's API
  *unreleased* two weeks after 2.15.0 shipped it; the 10-07 sharpening's grep named `docs/wiki docs/guide
  docs/operations docs/design`, although the 2026-09-24 entry had made `docs/plans/` a swept root for §2.
  Sharpening (folded into §2): the grep includes `docs/plans`.
- 2026-10-25: **§1 lock-order — a task-local lock in a closure, missed by name.** The fault classes' hand-off slots
  (`Opened` aliases, `failed` in `faults/grant.rs`) went unrowed; the field grep found the aliases only with the alias
  sweep, and `failed` hid because the word occurs in another row's prose. Sharpening (folded into §1's practice): match
  a lock site to a row by **name and file together**, never by name alone.
- 2026-10-25: **§1 behavioural claims — "takes no lock of this table" on rows 61 and 67** held for two weeks while
  `kv_set` reached `apply_and_notify` and row 7. Row 56 states the same shape correctly; the claim was copied, not read.
  Sharpening: a row that says a call "takes no lock" is checked by following the call to its first lock, as the
  behavioural-claim rule already says for *held across*.
- 2026-12-23: **cadence — no pass from 2026-10-25 to 2026-12-23**, across seven releases; the skill had no trigger
  and still swept reader pages, read the gate list from the workflows and had no sweep for owner-signed records,
  sim seams, the acceptor model or counted windows (found by the quality-skills review). Sharpening (folded in):
  the skill runs once per MINOR after the docs housekeeping pass, is bounded to the wiki notebook, and carries
  the four sweeps; a gap longer than one MINOR is itself a ledger entry.
