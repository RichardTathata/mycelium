# dev/docs-site — how the documentation site is made and held

↑ [dev/](dev.md)

The pages are the repository's own Markdown; there is no second source. [`scripts/build-docs-site.py`](../../../scripts/build-docs-site.py)
copies the pages that [`mkdocs.yml`](../../../mkdocs.yml)'s `nav` names into `.docs-stage/`, maps every link (inside
the site, or to GitHub at the built commit), gives headings GitHub's anchors, and runs Zensical there, strictly (MkDocs
with Material is the fallback). Running a generator on `mkdocs.yml` directly does not work.

**Who holds what.** What needs no package runs in `make check` and in `ci.yml`'s `documentation` job; recordings, both
builds and the browser are in [`docs-site.yml`](../../../.github/workflows/docs-site.yml).

| To be true | Held by |
|---|---|
| Every link and anchor of a site page resolves | `build-docs-site.py --stage-only` |
| Code on a page is a marked region (`ANCHOR:`) of a program CI runs | `sync-snippets.py` |
| An example page or theme page has its template's shape ([templates](../../templates/)) | `check-example-pages.py`; its baseline only shrinks |
| Everything a reader can reach (features, subcommands, programs, routes, SDK methods) is a row of [`docs/examples/capabilities.toml`](../../examples/capabilities.toml), with the examples that show it | `check-capabilities.py`, which also makes `docs/reference/capabilities.md` |
| Every reader page has one row with its destination and state | `check-coverage-map.py` over [`docs/coverage-map.toml`](../../coverage-map.toml) |
| A `refreshed` page has no history, over the whole file | the same, with `check-no-history.py`'s rules and its scope (`kind()`) |
| Every name a diagram shows is in the code | `check-scene-names.py` |
| The static figure is its scene's | `scene-to-mermaid.mjs --check` |
| A diagram seeks purely, and nothing covers anything in either layout | `docs/assets/viz/generic.test.mjs` |
| No sideways scrolling, 11 px text, 16 px glyphs, 40 px buttons, both schemes | `check-docs-site.mjs`, which also keeps pictures |

**A diagram** is a scene: JSON lines in [the trace format](../../examples/traces/FORMAT.md), drawn by one renderer
(`docs/assets/viz/generic.js`) from closed lists. The 23 patterns
(`docs/examples/scenes/p*`, the page `docs/examples/patterns.md`) are what an example's scene is composed from, and
[`docs/templates/scene.py`](../../templates/scene.py) writes one without counting milliseconds. A new mark needs its place in the legend's scenes
(`docs/examples/scenes/legend-*`), or the renderer's test fails.

**Lessons.**
- Markdown that GitHub draws is not what Python-Markdown draws: a list or a table right under a paragraph, and lists
  nested by two or three spaces. The build lays them out again rather than the authors.
- A link whose text runs over two lines is a link. A line-by-line reading passed eight that the strict build refused.
- Mermaid reads `;` in a sequence diagram as the end of a statement. Two figures of the guide had been drawing a parse
  error; the check for small text found them, because Mermaid sets its error at 6 px.
- The theme remembers the colour scheme of the last visit, so a browser check that only emulates the scheme looks at
  one scheme twice. It clears the storage, and asserts which scheme it got.
- `CHANGELOG.md` and the deprecations ledger (about 1.4 MB each) are linked and not served.
