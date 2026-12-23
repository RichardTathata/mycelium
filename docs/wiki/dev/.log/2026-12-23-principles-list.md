## [2026-12-23] ingest | one canonical principles list at docs/philosophy.md#principles

- **Durable:** the principles every tier checks against (adversarial review per PR, the release housekeeping pass,
  the periodic audits) are one list, `docs/philosophy.md` § Principles: Promise Theory, no coordinator, library not
  platform, detection not prevention at Layer I, owner-signed records, unconditional Individual-scope forwarding,
  constructive example domains. Each item is one or two sentences and a pointer to the page or code that states it
  in full. Principle conformance is judged, never gated. The list is not the whole check: the litmus tests,
  Property 9 and `CLAUDE.md`'s hot invariants apply beside it. Each item has its own anchor (`#principle-…`), so a
  citation does not depend on the item's position.
- **Schema:** `AGENTS.md` now says the page a principle points to keeps its full statement, and any other page
  links to the principle's anchor and does not restate it.
- **Pages touched:** `dev/operations.md` (framing discipline), `dev/owner-signed-records.md` (§ Why),
  `dev/architecture/layers-and-crates.md` (core design rule 4) — each restatement now points to its principle.
  `dev/examples.md` is principle 7's target, so it keeps its full statement and gains a link.
  `dev/diagnostics.md`'s detector rule is not principle 4 (that one is scoped to Layer I) and is left unlinked.
