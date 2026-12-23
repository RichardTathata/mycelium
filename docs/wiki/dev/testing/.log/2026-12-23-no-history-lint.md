## [2026-12-23] ingest | Reader pages carry no history: the rule and `scripts/check-no-history.py` (#1137)

The examples-first documentation proposal's Phase 0 authoring rule. A reader page says what the library does now; the
evidence goes in the PR body, `CHANGELOG.md`, design records, plans and this wiki.

- **The rule's homes:** `CLAUDE.md` (§ Reader pages carry no history, kept to the rule, the three allowed forms, the
  evidence homes and a pointer; one sentence in rule 5), `.claude/commands/adversarial-review.md` check 10,
  `RELEASING.md` § 6 and § 6b (docs housekeeping from 3.1), one line in the root `AGENTS.md`
  (`agent_guide::tests::the_sizes_are_bounded` holds it to 2 048 bytes).
- **The scope is defined once,** in the script's `kind()`; the other homes point there rather than copy it (the first
  round had five copies that already disagreed).
- **The round-1 review** (an independent agent) found the first version followed an older plan revision: it allowed
  "Available from 2.x" and a security-notice box and named a `docs/upgrading/` that does not exist, kept version stamps,
  ledger refs and plan links report-only, let a `git mv` from the wiki into the guide pass with no added lines, knew
  only `2.x` versions, and let a compatibility word 50 characters back excuse any stamp. All fixed: the allowed forms
  are a compatibility requirement, a *Scheduled change* box and an install command; the three are strict off
  `docs/features/`; a rename into scope counts whole; any major; the compatibility clause breaks at punctuation and
  narrative markers.
- **Fail-first:** the 123-case suite ran case by case against the first version (55 cases failed), and 24 faults were
  planted one at a time in a copy of the new script. 22 failed it at once. The install-command fault survived, because
  the case's sentence began "Pin", a compatibility word, so the case was rewritten and then failed. A `+++`-header
  fault was equivalent: hunks are read from `@@` lines in a per-file diff, so a `+++` content line cannot reset
  anything. The first version fails `plus-plus-content-line`.
- **Round 2:** an edited line is read whole, on purpose (the plan lead's decision): run with `--base HEAD^1` on the
  v2.44.0, v2.43.0 and v2.42.0 release merges it finds 8, 6 and 7 findings on lines those releases rewrote, so a
  release removes a stamp instead of swapping `(unreleased; …)` for a version. `§` is a ledger ref only bare or in a
  ledger link; parenthesised and `unreleased` stamps, `X.Y.Z adds`, letter rows and file-named plan rows are caught;
  two-part quantities and external `plans/` URLs are not. 15 new cases failed against the round-1 script.

Pages: `dev/testing/verification-policy.md` (§ Beside the rules: a reader page carries no history).
