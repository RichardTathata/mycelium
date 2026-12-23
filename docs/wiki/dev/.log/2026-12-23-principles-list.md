## [2026-12-23] ingest | one canonical principles list at docs/philosophy.md#principles

- **Durable:** the principles every tier checks against (adversarial review per PR, the release housekeeping pass,
  the periodic audits) are one list, `docs/philosophy.md` § Principles: Promise Theory, no coordinator, library not
  platform, detection not prevention at Layer I, owner-signed records, unconditional Individual-scope forwarding,
  constructive example domains. Each item is one or two sentences and a pointer to the page or code that states it
  in full. Principle conformance is judged, never gated.
- **Schema:** `AGENTS.md` now says a page links to the section and never restates it.
- **Pages touched:** `dev/operations.md` (framing discipline), `dev/owner-signed-records.md` (§ Why),
  `dev/diagnostics.md` (detector design rules), `dev/examples.md` (example domains),
  `dev/architecture/layers-and-crates.md` (core design rule 4) — each restatement now points to the anchor.
