## [2026-12-23] ingest | /publication-lint upgraded: what-is-proven as its read-only source, the principles list

- `.claude/commands/publication-lint.md` rewritten: a boundary line; the full target list (both decks, papers 1, 2a,
  2b and monetary-ecology, the LinkedIn post and research guide, philosophy, positioning's expansions, the README
  hero and router, the GitHub and `Cargo.toml` descriptions); `what-is-proven.md` as the status source, read and
  never written.
- Rules corrected: "linearizable" is allowed for the commitment award (`AwardedLinearizable`,
  `mycelium-commitment/src/lib.rs`); "guarantee" names a guarantee-catalogue entry; detection-not-prevention is a
  Layer I rule, and enforcement above it carries *where you configure*; the Byzantine ceiling is cited at
  `src/consensus.rs` and `philosophy.md` § What This Architecture Is Not. Principles are checked against
  `philosophy.md#principles`, including that no deck promises what no single agent can keep.
- Both decks' dated proof slides replaced by a link to `what-is-proven.md`; `check-materials.py`'s `STALE` list
  refuses the dated phrasing. The overclaim ledger's reused run numbers 3–6 (2026-09-26 to 2026-10-25) renumbered
  17–20. `proposition-alignment.md` no longer says the lint refreshes `what-is-proven.md`.
- Page touched: [publications](../publications.md). Folder notes unchanged.
