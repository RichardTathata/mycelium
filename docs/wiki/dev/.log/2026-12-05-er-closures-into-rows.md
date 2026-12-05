## [2026-12-05] ingest | the engineering review's closures copied into the plan rows (rule 2)

- The follow-up the release owner's §5b decision for v2.41.0 left open: the closures of the engineering review's
  rows lived only in their PRs. Each row closed by a merged PR now carries a *closed on evidence* table quoting its
  promises beside the code or test at `main` `d8d1e3cf` (`path:line`, test names), with *not built* or *unverified*
  where nothing delivers: tier 1 (ER1–ER9, ER5 PR 1, ER6 and ER6-T's fence half) and the follow-ups E1 and E2 in
  `docs/plans/engineering-review-urgent-fixes.md`; ER10–ER33 and bucket W in
  `docs/plans/external-engineering-review-2026-11-26.md`; buckets K and T, already closed in the rows, checked and
  given their test files (ER47's count corrected to 29 command lines). Every named test was grepped at `main`;
  every cited file exists and every line is within it. Written from the PR bodies and merged diffs, cited at the
  code; nothing was built or run, so a "seen failing first" rests on the PR.
- **What the record had wrong.** ER33 was marked delivered and the urgent plan's §14 said R10-06's draw counter
  "is built"; it was taken out of #854 before merge (`ace5e286`: the co-op `--faults replay` step diverged), as
  `deprecations.md` §155 and the PR say — ER33 is now *partly delivered* and §14 carries the reversal. ER24's *not
  built* named R14-04, which ER10 closed; the open half is D7's second PR. Several *State now* lines credited E1 or
  E2 with rows they did not touch; ER10, ER11, ER13, ER18, ER20, ER21, ER23, ER28 and ER30 carried *not built*
  items not marked in place; D4's reproduction (the blob-reuse gap) was open and not listed.
- **Shipped documents found to contradict the code at `main`** (not changed here; for a follow-up):
  `docs/features/artifact-library.md` and `deprecations.md` §141 say a full store is answered `503 not written` on
  the WASM host's publish, where ER43 made it `507 store_full` (`mycelium-wasm-host/src/gateway.rs:104`), and the
  SDKs' artifact docs and `mycelium-ts/tests/artifacts.test.ts` follow the old answer;
  `docs/features/presence-bands.md` gives `prov.presence_floor` rev 4 without `reserved_name` (rev 5 at `main`);
  `docs/features/demand-provisioning.md` gives `prov.demand_response` rev 3 (rev 4);
  `docs/reference/configuration.md`'s `max_store_entries` row says a refused write answers `-32027` on MCP / A2A
  (only a call mint does) and omits the fire-and-forget writers ER43 left; `src/agent/state_machine.rs:298` still
  calls the state key durable; the CHANGELOG's 2.41.0 ER9 entry says "governed" has one definition while three
  readers keep their own (ER9-F1); ER6-T's fourth form is in no *not built* list
  (`docs/features/tuple-space.md`, `what-is-proven.md`).
- Lesson: a closure written after the tag still finds the record's errors — the plan said built where a revert had
  taken the code out. A State line is checked against `main`, not against the PR's title.
