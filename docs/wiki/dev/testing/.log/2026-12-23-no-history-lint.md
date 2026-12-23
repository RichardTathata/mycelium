## [2026-12-23] ingest | Reader pages carry no history: the rule and `scripts/check-no-history.py` (#1137)

The examples-first documentation proposal's Phase 0 authoring rule. A reader page says what the library does now; the
evidence goes in the PR body, `CHANGELOG.md`, `docs/upgrading/`, the ledger, design records, plans and this wiki.

- **The rule's homes:** `CLAUDE.md` (§ Reader pages carry no history, and one sentence in rule 5),
  `.claude/commands/adversarial-review.md` check 10, `RELEASING.md` § 6, one line in the root `AGENTS.md` (1 840 of
  its 2 048 bytes, `agent_guide::tests::the_sizes_are_bounded`).
- **The gate:** diff mode only fails a change on its own added lines; CI diffs against `HEAD^1` (the merge commit's
  base on a pull request), so the documentation job's checkout is two commits deep. `--all` at introduction: 377
  strict, 812 reported, 265 reader files.
- **Carve-outs, from an outside review the maintainer shared:** `what-is-proven.md` is exempt (the evidence record);
  `docs/features/` is report-only until the feature-page contract PR (the template still asks for plan rows; the
  contract change was kept out of this PR to keep it one surface); a compatibility statement is not a version stamp.
- **Choices the proposal left open:** version stamps, ledger refs and plan links are reported, not enforced (a release
  PR replaces `Unreleased` with the version on `what-is-proven.md`, and the feature-page template still asks for plan
  links until its own rewrite); the plan-row window is 60 characters; the generated catalogues are exempt.
- **Fail-first:** the suite (71 cases then, 70 after the carve-outs) ran with no script (every case failing), then 17 faults planted in the script
  one at a time (code spans, fences, comments, diff reading every line, no untracked files, no rename detection, the
  evidence columns, the boxes, the exemptions, the plan-word window, the escape, a narrative word made strict, `--all`
  failing, an example's code read; then compatibility skipping removed, a "since" stamp read as compatibility,
  the feature pages made strict, `what-is-proven.md` not exempt) — each failed the suite.

Pages: `dev/testing/verification-policy.md` (§ Beside the rules: a reader page carries no history).
