# For whoever writes a page

One page to read before the first page you write. Who holds what is in
[the wiki's page on the site](../wiki/dev/docs-site.md); this is the order of work.

**Look first** at a finished page, on GitHub and on the site: [six food pickups](../examples/redistribution-cn.md). Then
build the site once:

```bash
python3 -m venv .venv && .venv/bin/pip install -r docs/requirements-docs.txt
PATH="$PWD/.venv/bin:$PATH" python3 scripts/build-docs-site.py --serve     # http://127.0.0.1:8000/
```

## How a page sounds

Short sentences and plain words, for somebody who has read no other page. Say what the library does now: no dates, no
release, issue or plan numbers, no "used to". Say what it does not do as plainly as what it does. It is a library, not a
platform. Every scene is in Riverside, a town of co-operatives: food, seeds, repairs, bikes, a small power grid.

**True to the code**, in three places where a page goes wrong most easily:

- A number said in words (half, more than half, always, only) is checked against the comparison in the code.
- Where a setting does nothing without a Cargo feature, or a claim holds in one build only, the page names it.
- What a run does not test stands under "What it does not exercise", or under Limitations. A rule at a gateway, for one,
  holds only for calls that come in through it, unless the provider checks for itself.

## An example page

1. Find the program's row in [`capabilities.toml`](../examples/capabilities.toml) and in the matrix of
   [`examples/README.md`](../../examples/README.md). Only a program that CI runs (✓ or ✓ᵖ) can be quoted.
2. **Scene.** Choose its patterns from [the twenty-three](../examples/patterns.md). Copy [`scene.py`](scene.py) out of the
   repository, put the program's own names in, and write `docs/examples/scenes/<slug>.scene.jsonl`. At most 12 glyphs,
   four to seven steps, 8 to 20 seconds. Keys, rules and reasons are the code's own, and the header's `anchors` name the
   files they are in.
3. **Code.** Mark the lines to quote in the program with `// ANCHOR: name` and `// ANCHOR_END: name`. Each mark must be
   quoted by a page.
4. **Page.** Copy [`example-page.md`](example-page.md) to `docs/examples/<slug>.md`. Leave the figure and the code fences
   empty and let the scripts fill them. Take the output from the CI job's log, not from memory, and name its case on the
   line before the fence: `<!-- output: examples::redistribution_cn -->`. CI compares the two. `…` in a line stands for
   what varies, and a line that is only `…` for lines left out. Where no log can show it: `<!-- output: not compared:
   <why> -->`, which is listed at every run. Every block that is not Mermaid, quoted code or commands needs the mark,
   whatever its language; commands stand in a `bash` block, and nothing they print stands among them.
5. **The README text it replaces** goes: the README, the guide and the feature page link the new page instead.

## A theme page

1. Its name and subject are in `[planned]` of [`coverage-map.toml`](../coverage-map.toml), and the rows that go `into` it
   are its sources. Read them, and check what they say against the code.
2. Copy [`theme-page.md`](theme-page.md) to `docs/<develop|operate|secure|audit>/<name>.md`. Code is a snippet of a program
   CI runs, as above; only a one-line command or a configuration key is written directly.
3. Link an example by its page; while it has none, by the example index.
4. **Do not delete the old page.** Feature pages, gates and the program itself name these files. An old page goes when all
   of its destinations are written, in one change that moves every link, made by whoever leads the pages. Its row stays
   `old` until then. Tell the lead which old pages your batch has emptied, and what you found in them that has no place.

## The map row, the navigation and the other shared files

A new page needs two lines, or the gates fail: a row in `docs/coverage-map.toml`

```toml
"docs/operate/diagnosing.md" = { state = "refreshed", fate = "new" }
```

(and its line in `[planned]` goes), and its place in `nav:` of `mkdocs.yml`. `refreshed` holds the whole file to the
no-history check.

Several hands write at once, so **the files below are touched only in the last commit of a batch**, after the branch has
taken in its base once more:

`mkdocs.yml` · `docs/coverage-map.toml` · `docs/examples/capabilities.toml` and `docs/reference/capabilities.md` ·
`examples/README.md` · `docs/features/registry.toml` · `docs/operations/what-is-proven.md` · the hubs, `docs/journey/` and
`docs/start-here.md` · `CHANGELOG.md` · `Makefile` and `.github/workflows/`

Templates, renderer, player, style and gates belong to the lead of the pages. Write what is wrong with them, and do not mend
them in a batch.

## Before you hand over

```bash
python3 scripts/sync-snippets.py --write              # fills the code
node scripts/scene-to-mermaid.mjs --write             # fills the figure
python3 scripts/check-capabilities.py --write         # the list of capabilities links the new page
python3 scripts/build-docs-site.py --stage-only       # links and anchors
python3 scripts/check-example-pages.py --base origin/main
python3 scripts/check-coverage-map.py --base origin/main
python3 scripts/check-capabilities.py
python3 scripts/check-scene-names.py
python3 scripts/check-no-history.py
node docs/assets/viz/generic.test.mjs
node scripts/check-docs-site.mjs site --shots shots   # after a full build: 360 px, and pictures of the leading pages
```

The `scripts/test-check-*.py` suites and `test-docs-site-gates.py` test the gates, not your page: run one only when you
have changed its gate, and leave the rest to CI. Work on a fast disk, one build in a worktree at a time, and never
search a whole disk.

A false claim in an old text may stand in more places. Send it to the lead of the pages with the code that contradicts
it: the feature's page, its entry in the registry, a guarantee or a row of what is proven may have to change with it.

Then look at your pages yourself, at 360 and 1280 px, light and dark, with the diagram playing. A gate sees that nothing
overlaps; only you see whether the story is clear.
