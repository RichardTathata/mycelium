## [2026-11-29] ingest | ER42: the append-merge dedupes by whole paragraph

Engineering review R27 (wiki). `DirectReconciler::merge` skipped a proposal when `body.contains(piece.trim())`, so
any proposal whose text occurred inside the section — a statement quoted in an earlier notice, "Open." inside a
longer sentence, an earlier proposal in the same batch — was dropped while its heading and attributes applied and
the drain counted it applied; `LlmReconciler`'s fallback is the same merge. The trim also took a Markdown code
block's first-line indent. The durable finding: **an idempotency dedupe must compare the unit the merge appends** —
whole paragraphs, exactly — or it doubles as a silent filter. `holds_edit` (also ER40's "already applied" test)
now matches a run of whole paragraphs; stored text loses only surrounding blank lines; the LLM output is stored the
same way.

Pages: `companions/wiki.md` (the reconcile bullet). Outside the wiki: the feature page `wiki-substrate.md`;
`deprecations.md` §TBD-ER42; `CHANGELOG.md`.
