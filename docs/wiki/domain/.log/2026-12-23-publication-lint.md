## [2026-12-23] ingest | /publication-lint upgraded: what-is-proven as its read-only source, the principles list

- `.claude/commands/publication-lint.md` rewritten: a boundary line; the full target list (both decks, papers 1, 2a,
  2b and monetary-ecology, the LinkedIn post and research guide, philosophy, positioning's expansions, the README
  hero and router, the GitHub and `Cargo.toml` descriptions); `what-is-proven.md` as the status source, read and
  never written.
- Rules corrected: "linearizable" is allowed for the commitment award (`AwardedLinearizable`,
  `mycelium-commitment/src/lib.rs`); "guarantee" names a guarantee-catalogue entry; detection-not-prevention is a
  Layer I rule, and enforcement above it carries *where you configure*; the Byzantine ceiling is cited at
  `src/consensus.rs` and `philosophy.md` § What This Architecture Is Not. Targets are checked against every entry
  of `philosophy.md#principles`; "no deck promises what no single agent can keep" is the skill's reading of its
  Promise Theory entry. Build-feature qualifiers follow the feature pages: the evidence journal and the action
  evaluator need `gateway` and `tls`, RBAC and OIDC need `compliance`. The links and figures of the targets the gate
  does not scan (philosophy, the papers, the LinkedIn post) are checked by hand.
- Both decks' dated proof slides replaced by a link to `what-is-proven.md`; `check-materials.py`'s `STALE` list
  refuses the dated phrasing and any "as of <date>" in a deck. The overclaim ledger's reused run numbers 3–6
  (2026-09-26 to 2026-10-25) renumbered 17–20; `proposition-alignment.md`, `zero-gaps.md` and paper 2a's data README
  cite the new numbers. `proposition-alignment.md` no longer says the lint refreshes `what-is-proven.md`.
- Page touched: [publications](../publications.md). Folder notes unchanged.
