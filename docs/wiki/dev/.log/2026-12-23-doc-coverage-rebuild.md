## [2026-12-23] ingest | /doc-coverage rebuilt around the capability map and the four themes

**What:** `.claude/commands/doc-coverage.md` is rebuilt for the examples-first documentation refresh. Its grid is
capability × {Example, Developer, Operations, Security, Audit, Reference, Limitation}, replacing the
WHAT · WHY · HOW × Dev · Ops matrix; WHY becomes one question inside each theme cell (what is promised, by whom, at
what strength). It owns two checks of the release docs housekeeping pass (`RELEASING.md` § 6b, which says when they
run and what blocks the tag): the capability-map check and the fresh-reader run. Pages touched: `docs/analysis/doc-coverage.md` (header, a § Fresh-reader runs, § Re-run
guidance), `wiki.md`'s store row, `dev/examples.md`, `dev/testing/verification-policy.md`.

**Durable knowledge:**
- **The inventory is derived, never listed.** The handle grep matches by return type (`-> …Handle`) across all of
  `src/`, so a new handle such as `schemas()`, or one in another file's `impl GossipAgent` block, cannot be missed by
  a name list; the companion set is `ls -d mycelium-*/ *-mycelium/` less the core and the two `*-free-tests` crates
  (fifteen packages). A handful of concept rows (the layers, the scopes, membership and `cluster_name`, groups,
  legible emergence) stay named, because no registry entry holds them.
- **A quoted git pathspec ending in `/` matches nothing.** `git log -- '*-mycelium/'` returns no commits while
  `'*-mycelium/**'` returns every commit to the two Python companions; the unquoted `mycelium-*/` worked only because
  the shell expanded it. Any skill that diffs by glob quotes it and ends it in `/**`.
- **The mechanics belong to the gates.** The skill lists them as preconditions and spends its effort on three
  questions no gate answers: is the prose true, does the example demonstrate its feature, does a fresh reader
  understand it.
- **Principle conformance is judged, never gated,** against the one list at `docs/philosophy.md#principles`.
- **An auditor never audits pages it wrote**, inside a run too: a page fixed in the grid step is re-checked by a
  fresh agent, and each repeat fresh-reader run uses a new reader. A pass that could not be independent is recorded
  as such.
- **Feature-pages question 3 reads the registry's machine-only `plans` key** and checks plan rows, Limitations and
  the ledger both ways; until the feature-page contract PR adds the key, it reads the page's plan links and marks the
  answer `pre-plans-key`.
