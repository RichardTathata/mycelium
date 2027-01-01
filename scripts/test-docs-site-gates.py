#!/usr/bin/env python3
"""Mutation checks for the documentation site's gates: build-docs-site.py (its stage and links), sync-snippets.py,
check-example-pages.py, check-coverage-map.py, check-capabilities.py and scene-to-mermaid.mjs. Each planted fault must be named; the repository
itself must pass. The last one needs Node. --list: the cases."""
import contextlib
import importlib.util
import io
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# Verification policy rule 3: each case prints `@@case@@ <suite>::<case>` as it starts; --list names them all.
SUITE = 'scripts/test-docs-site-gates.py'


def module(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), ROOT / f'scripts/{name}.py')
    m = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = m
    spec.loader.exec_module(m)
    return m


site, snippets, pages, coverage, capabilities = (module(n) for n in (
    'build-docs-site', 'sync-snippets', 'check-example-pages', 'check-coverage-map', 'check-capabilities'))
CASES = {}


def case(fn):
    CASES[fn.__name__.replace('_', '-')] = fn
    return fn


@contextlib.contextmanager
def repo(files, commit=False):
    with tempfile.TemporaryDirectory(prefix='mycelium-docs-gates-') as d:
        root = Path(d).resolve()
        for name, text in files.items():
            (root / name).parent.mkdir(parents=True, exist_ok=True)
            (root / name).write_text(text, encoding='utf-8')
        git = lambda *a: subprocess.run(['git', '-c', 'user.name=t', '-c', 'user.email=t@example.test', *a], cwd=root, check=True, capture_output=True)
        git('init', '-q')
        git('add', '-A')
        if commit:
            git('commit', '-q', '-m', 'base')
        yield root


def has(problems, text):
    assert any(text in p for p in problems), f'{text!r} is not in {problems}'


# ── build-docs-site ──────────────────────────────────────────────────────────────────────────────────────────────
SITE = {
    'mkdocs.yml': 'site_name: x\nnav:\n  - Home: docs/index.md\n  - "A: b": docs/guide/one.md\n  - Map: docs/README.md\n  - Ex:\n      - examples/README.md\nplugins:\n  - search\n',
    'docs/index.md': '# Home\n', 'docs/README.md': '# Map\n', 'src/lib.rs': '', 'docs/pic.svg': '<svg/>',
    'docs/guide/one.md': '# One\n\n## Two words\n\n## Two words\n',
    'examples/README.md': '# Ex\n\n<a id="here"></a>text\n', 'docs/deck.html': '<a href="guide/one.md#two-words">x</a>',
}


def stage(page_text, **more):
    with repo({**SITE, 'docs/guide/one.md': page_text, **more}) as root:
        problems, _ = site.build_stage(root, root / 'out', 'REF', 'v1.0.0')
        return problems, {p.relative_to(root / 'out').as_posix(): p.read_text(encoding='utf-8') for p in (root / 'out').rglob('*') if p.is_file()}


@case
def links_inside_and_outside_the_site():
    problems, out = stage('[a](../README.md) [b](../../examples/README.md#here) [c](../../src/lib.rs) [d](../../src) ![e](../pic.svg)\n'
                          '[f](https://github.com/RichardTathata/mycelium/blob/main/docs/index.md) [g](https://example.test/x.md)\n')
    page = out['docs/guide/one.md']
    assert not problems, problems
    gh = 'https://github.com/RichardTathata/mycelium'
    for want in ('[a](../documentation-map.md)', '[b](../repo/examples/README.md#here)', f'[c]({gh}/blob/REF/src/lib.rs)',
                 f'[d]({gh}/tree/REF/src)', '![e](../pic.svg)', '[f](../index.md)', '[g](https://example.test/x.md)'):
        assert want in page, (want, page)
    assert 'docs/pic.svg' in out and 'docs/repo/examples/README.md' in out


@case
def a_link_over_two_lines_and_one_in_a_list():
    problems, out = stage('See [the\nmap](../README.md).\n\n- x\n  [y](../README.md)\n')
    assert not problems and out['docs/guide/one.md'].count('../documentation-map.md)') == 2


@case
def code_is_left_alone():
    problems, out = stage('`[a](no.md)` and\n\n```\n[b](no.md)\n# not a heading\n```\n')
    assert not problems, problems
    assert '`[a](no.md)`' in out['docs/guide/one.md'] and '\n# not a heading\n' in out['docs/guide/one.md']


@case
def a_missing_file_fails():
    has(stage('[a](../nothing.md)\n')[0], '../nothing.md: no such file')


@case
def a_missing_anchor_fails():
    has(stage('[a](../../examples/README.md#nowhere)\n')[0], '#nowhere: no such anchor')


@case
def links_in_every_spelling_are_read():
    for text, say in [("[x](missing.md 'title')", 'missing.md: no such file'), ('[x](missing.md (title))', 'missing.md: no such file'),
                      ('[x]( missing.md )', 'missing.md: no such file'), ('[x](/missing.md)', 'a link from the root'),
                      ('<a href=missing.md>x</a>', 'missing.md: no such file'), ('<!-- a note --> [x](missing.md)', 'missing.md: no such file'),
                      ('[x][nope]', 'no line defines that name'), ('[nope][]', 'no line defines that name'),
                      ('[x][it]\n\n[it]: missing.md', 'missing.md: no such file'), ('[x](../../CHANGELOG.md#no-such)', '#no-such: no such anchor'),
                      ('[x](../../src/lib.rs#L9)', 'the file has no such line')]:
        has(stage(text + '\n', **{'CHANGELOG.md': '# Changes\n'})[0], say)
    fine = "[x](../README.md 'title') <a href=../README.md>x</a> [y][it] <!-- [z](no.md) --> [w](../../CHANGELOG.md#changes) [v](../../src/lib.rs#L1)\n\n[it]: ../README.md\n"
    problems, out = stage(fine, **{'CHANGELOG.md': '# Changes\n', 'src/lib.rs': 'x\n'})
    assert not problems, problems
    assert 'href="../../documentation-map/"' in out['docs/guide/one.md'] and '[it]: ../documentation-map.md' in out['docs/guide/one.md']


@case
def a_link_baseline_added_with_the_link_does_not_excuse_it():
    with repo({**SITE, 'docs/guide/one.md': '[x](no.md)\n'}, commit=True) as root:
        (root / 'scripts').mkdir()
        (root / site.BASELINE).write_text('docs/guide/one.md: no.md: no such file\n')
        with contextlib.redirect_stdout(io.StringIO()) as out:
            assert site.main(['--root', str(root), '--stage-only']) == 0, out.getvalue()
            assert site.main(['--root', str(root), '--stage-only', '--base', 'HEAD']) == 1
        assert 'mend the link instead' in out.getvalue()


@case
def a_link_out_of_the_repository_fails():
    has(stage('[a](../../../etc/hosts)\n')[0], 'no such file')


@case
def a_raw_html_link_is_written_for_the_built_address():
    problems, out = stage('<a href="../README.md">m</a>\n')
    assert not problems and 'href="../../documentation-map/"' in out['docs/guide/one.md'], out['docs/guide/one.md']


@case
def a_linked_html_page_is_served_with_its_links_mapped():
    problems, out = stage('# One\n\n## Two words\n\n[d](../deck.html)\n')
    assert not problems and 'href="guide/one/#two-words"' in out['docs/deck.html'], out.get('docs/deck.html')


@case
def a_nav_entry_without_a_file_fails():
    has(stage('x\n', **{'mkdocs.yml': SITE['mkdocs.yml'].replace('docs/index.md', 'docs/gone.md')})[0], 'nav names docs/gone.md')


@case
def headings_get_githubs_anchors():
    page = stage('# One\n\n## Two words\n\n## Two words\n\n## A — `b` & c\n')[1]['docs/guide/one.md']
    for a in ('{ #one }', '{ #two-words }', '{ #two-words-1 }', '{ #a--b--c }'):
        assert a in page, (a, page)


@case
def lists_and_tables_are_laid_out_for_the_generator():
    page = stage('Text:\n- a\n  more\n  - b\n\n    ```sh\n    x\n    ```\n1. c\n\nText\n| a |\n|---|\n')[1]['docs/guide/one.md']
    assert 'Text:\n\n- a\n    more\n    - b\n\n        ```sh\n        x\n        ```\n' in page, page
    assert 'Text\n\n| a |' in page, page


@case
def front_matter_is_left_alone():
    top = '---\nhide:\n  - toc\n---\n'
    assert stage(top + '\n# One\n')[1]['docs/guide/one.md'].startswith(top)


@case
def another_directory_is_never_removed():
    with repo({**SITE, 'out/mine.txt': 'x'}) as root:
        try:
            site.build_stage(root, root / 'out', 'REF', '')
        except SystemExit as e:
            assert 'was not made by this script' in str(e) and (root / 'out/mine.txt').exists()
        else:
            raise AssertionError('it was replaced')


@case
def a_run_that_was_killed_does_not_block_the_next():
    with repo(SITE) as root:
        out = root / 'out'
        site.fresh(out)
        (out / 'docs').mkdir()
        (out / 'docs/half.md').write_text('x')
        real = shutil.rmtree
        try:
            shutil.rmtree = lambda p, *a, **k: (_ for _ in ()).throw(KeyboardInterrupt)  # killed while it clears
            try:
                site.fresh(out)
            except KeyboardInterrupt:
                pass
        finally:
            shutil.rmtree = real
        site.build_stage(root, out, 'REF', '')
        assert not (out / 'docs/half.md').exists()


@case
def the_link_baseline_only_shrinks():
    assert site.against_baseline(['a', 'b'], {'a'}) == ['b']
    has(site.against_baseline([], {'a'}), 'mended')


@case
def the_site_itself_stages():
    with tempfile.TemporaryDirectory() as d:
        problems, n = site.build_stage(ROOT, Path(d) / 'out', 'main', '')
    assert n > 200 and not problems, problems


# ── sync-snippets ────────────────────────────────────────────────────────────────────────────────────────────────
ROW = '| [`a`](x) · [src](a.rs) | · | · | · | · | Intro | CLI | · | · | · | {} | · |\n'
SNIP = {'examples/README.md': ROW.format('✓'), 'examples/a.rs': 'fn main() {\n    // ANCHOR: one\n    let x = 1;\n    // ANCHOR_END: one\n}\n',
        'docs/p.md': '# P\n\n<!-- snippet: examples/a.rs#one -->\n```rust title="a"\nlet x = 1;\n```\n'}


def snip(**change):
    with repo({**SNIP, **{k.replace('__', '/').replace('_dot_', '.'): v for k, v in change.items()}}) as root:
        return snippets.sync(root, ['docs/p.md'])


@case
def a_snippet_that_matches_passes():
    assert not snip()[0]


@case
def a_snippet_that_drifts_fails_and_is_refreshed():
    problems, new, _ = snip(docs__p_dot_md=SNIP['docs/p.md'].replace('x = 1', 'x = 2'))
    has(problems, 'differs from the source')
    assert new['docs/p.md'] == SNIP['docs/p.md']


@case
def a_region_that_is_missing_or_unused_fails():
    has(snip(docs__p_dot_md=SNIP['docs/p.md'].replace('#one', '#two'))[0], 'no such region')
    has(snip(examples__a_dot_rs=SNIP['examples/a.rs'] + '// ANCHOR: b\n// ANCHOR_END: b\n')[0], 'no page quotes this region')


@case
def a_marker_that_is_not_closed_fails():
    has(snip(examples__a_dot_rs=SNIP['examples/a.rs'].replace('_END', ''))[0], 'opened twice')


@case
def a_source_ci_does_not_run_fails():
    has(snip(examples__README_dot_md=ROW.format('·'))[0], 'CI does not run this file')


@case
def a_file_of_an_example_that_is_a_directory_may_be_quoted():
    row = ROW.format('✓').replace('(a.rs)', '(suite)')
    page = SNIP['docs/p.md'].replace('examples/a.rs', 'examples/suite/x.toml')
    marked = '# ANCHOR: one\nlet x = 1;\n# ANCHOR_END: one\n'
    with repo({'examples/README.md': row, 'docs/p.md': page, 'examples/suite/x.toml': marked}) as root:
        assert not snippets.sync(root, ['docs/p.md'])[0], snippets.sync(root, ['docs/p.md'])[0]
    with repo({'examples/README.md': row, 'docs/p.md': page.replace('suite/', 'suite-two/'), 'examples/suite-two/x.toml': marked}) as root:
        has(snippets.sync(root, ['docs/p.md'])[0], 'CI does not run this file')


@case
def a_unit_file_whose_folder_the_matrix_declares_may_be_quoted():
    page = SNIP['docs/p.md'].replace('examples/a.rs', 'examples/units/a/n.toml')
    marked = '# ANCHOR: one\nlet x = 1;\n# ANCHOR_END: one\n'
    row = ROW.format('·').rstrip()
    assert row.endswith('· |'), row
    for cell, fine in (('[✓](units/a/)', True), ('[✓](units/b/)', False), ('·', False)):
        with repo({'examples/README.md': row[:-3] + cell + ' |\n', 'docs/p.md': page, 'examples/units/a/n.toml': marked}) as root:
            problems = snippets.sync(root, ['docs/p.md'])[0]
            assert (not problems) == fine, (cell, problems)


@case
def every_snippet_in_the_repository_is_its_source():
    with contextlib.redirect_stdout(io.StringIO()) as out:
        code = snippets.main(['--check'])
    assert not code, out.getvalue()


# ── check-example-pages ──────────────────────────────────────────────────────────────────────────────────────────
PAGE = 'docs/examples/redistribution-cn.md'


def page_problems(old=None, new='', extra=None):
    """The gate over a copy of what it reads, with one replacement in the example page."""
    text = (ROOT / PAGE).read_text(encoding='utf-8')
    assert old is None or old in text, old
    with tempfile.TemporaryDirectory() as d:
        root = Path(d).resolve()
        for part in ('docs/examples/scenes', 'docs/features'):
            shutil.copytree(ROOT / part, root / part)
        for f in ('examples/README.md', 'docs/examples/capabilities.toml', 'mycelium-commitment/examples/redistribution_cn.rs'):
            (root / f).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / f, root / f)
        (root / PAGE).write_text(text if old is None else text.replace(old, new), encoding='utf-8')
        for f, t in (extra or {}).items():
            (root / f).parent.mkdir(parents=True, exist_ok=True)
            (root / f).write_text(t, encoding='utf-8')
        return pages.check(root)[0]


FAULTS = {
    'a-missing-section': ('## What to try next', '### What to try next', 'missing What to try next'),
    'no-player': ('data-flow-scene="', 'data-other="', 'has no player that names a scene'),
    'another-scene': ('scene: docs/examples/scenes/redistribution-cn', 'scene: docs/examples/scenes/legend-work', 'the player\'s scene is'),
    'no-figure': ('```mermaid', '```text', 'has no Mermaid figure'),
    'no-expected-output': ('**You should see**', '**Output**', 'does not say what you should see'),
    'no-stand-in': ('**What is a stand-in.**', '**Notes.**', 'no paragraph **What is a stand-in.**'),
    'a-limitation-without-a-link': ('([what is proven: performance under load](../operations/what-is-proven.md#performance-under-load))', '', 'a limitation links nothing'),
    'a-step-without-a-heading': ('### ⑤ A second', '### A second', 'the walkthrough\'s headings are'),
    'a-step-without-a-link': ('id="step-4"', 'id="x"', 'no link that shows step 4'),
    'another-ci-cell': ('ci: "✓"', 'ci: "·"', 'ci is'),
    'an-unknown-capability': ('capabilities: [AG7]', 'capabilities: [AG7, ZZ9]', 'capability ZZ9 is not in'),
    'a-capability-of-another-program': ('capabilities: [AG7]', 'capabilities: [AG7, AG1]', 'does not give AG1 to redistribution_cn'),
    'a-capability-left-out': ('capabilities: [AG7]', 'capabilities: []', 'gives it AG7'),
    'printed-output-without-a-mark': ('<!-- output: examples::redistribution_cn -->\n', '', 'a text block has neither an output mark'),
    'output-with-no-language': ('## Tested by', '```\n9 offers made\n```\n\n## Tested by', 'a plain block has neither an output mark'),
    'output-as-console': ('## Tested by', '```console\n9 offers made\n```\n\n## Tested by', 'a console block has neither an output mark'),
    'output-as-sh': ('## Tested by', '```sh\n9 offers made\n```\n\n## Tested by', 'a sh block has neither an output mark'),
    'output-among-commands': ('## Tested by', '```bash\ncargo run \\\n  --example x\n9 offers made\n```\n\n## Tested by', 'begins with no command this gate knows (COMMANDS): 9 offers made'),
    'output-in-a-pre': ('## Tested by', '<pre>9 offers made</pre>\n\n## Tested by', 'a <pre> block'),
    'code-without-its-snippet-line': ('## Tested by', '```rust\nfn invented() {}\n```\n\n## Tested by', 'a rust block has no snippet line'),
    'an-unknown-theme': ('themes: [develop, ', 'themes: [marketing, ', 'theme marketing is not one of'),
    'a-theme-without-its-link': ('(../audit/README.md)', '(../develop/README.md)', 'does not link the audit hub'),
    'an-unknown-pattern': ('patterns: [P21]', 'patterns: [P21, P24]', 'pattern P24 has no scene'),
    'other-patterns': ('patterns: [P21]', 'patterns: [P20]', 'the scene\'s patterns are'),
}
for _name, (_old, _new, _say) in FAULTS.items():
    CASES[f'page-{_name}'] = lambda o=_old, n=_new, s=_say: has(page_problems(o, n), s)


@case
def the_example_page_passes():
    assert not page_problems(), page_problems()


LOG = ('2027-01-01T10:00:00.0000000Z @@case@@ examples::a\n2027-01-01T10:00:00.0000000Z \x1b[1m  Running\x1b[0m a\n'
       '2027-01-01T10:00:01.0000000Z one: 7 crates\n2027-01-01T10:00:01.0000000Z two\n2027-01-01T10:00:01.0000000Z three\n'
       '2027-01-01T10:00:02.0000000Z ##[group]Run the next step\n2027-01-01T10:00:02.0000000Z late\n')


def compared(block, log=LOG, mark='<!-- output: examples::a -->'):
    with repo({'docs/examples/a.md': f'# A\n\n{mark}\n```text\n{block}\n```\n', 'logs/job.txt': log}) as root:
        return pages.check_executed(root, root / 'logs')


@case
def printed_output_is_what_the_run_printed():
    for block in ('one: 7 crates\ntwo\nthree', 'one: … crates\ntwo', 'one: 7 crates\n…\nthree', 'two\n\nthree'):
        assert not compared(block)[0], (block, compared(block)[0])
    for block, say in [('one: 9 crates\ntwo', 'one: 9 crates'), ('one: 7 crates\nthree', 'three'), ('three\n…\none: 7 crates', 'one: 7 crates'),
                       ('two\nlate', 'late'), ('one: 7', 'one: 7')]:
        has(compared(block)[0], f'did not print, where it should stand: {say}')
    folded = LOG.replace('Z one: 7', 'Z ##[group]a: the whole output\n2027-01-01T10:00:01.0000000Z one: 7')
    assert not compared('one: 7 crates\ntwo', folded)[0], 'a group that the script itself opens is not the next step'
    has(compared('two', mark='<!-- output: examples::b -->')[0], 'no job of this run printed @@case@@ examples::b')
    with repo({'docs/examples/a.md': '<!-- output: examples::a -->\n```console\none: 9 crates\n```\n', 'logs/job.txt': LOG}) as root:
        has(pages.check_executed(root, root / 'logs')[0], 'did not print')  # a mark is read whatever the language
    problems, n, left = compared('anything', mark='<!-- output: not compared: it needs a model -->')
    assert not problems and not n and left == ['docs/examples/a.md: not compared: it needs a model'], (problems, n, left)


@case
def two_pages_for_one_source_fail():
    has(page_problems(extra={'docs/examples/z.md': (ROOT / PAGE).read_text(encoding='utf-8')}), 'is carried by')


@case
def a_theme_page_is_held_to_its_template():
    good = '# T\n\n' + ''.join(f'## {s}\n\n' + {'Limitations': '- **Limitation:** x ([y](z.md)).\n\n', 'Examples that show this': '[e](../examples/redistribution-cn.md)\n\n'}.get(s, 'x\n\n')
                               for s in pages.THEME_SECTIONS)
    assert not page_problems(extra={'docs/audit/x.md': good}), page_problems(extra={'docs/audit/x.md': good})
    has(page_problems(extra={'docs/audit/x.md': good.replace('## How\n', '')}), 'the sections are not the template\'s')
    has(page_problems(extra={'docs/audit/x.md': good.replace('([y](z.md))', '')}), 'a limitation links nothing')
    has(page_problems(extra={'docs/secure/x.md': good}), 'does not name the theme secure')
    has(page_problems(extra={'docs/audit/x.md': good.replace('../examples/redistribution-cn.md', 'x.md')}), 'it links no example')
    assert not page_problems(extra={'docs/audit/x.md': good.replace('../examples/redistribution-cn.md', '../../examples/README.md')})


@case
def the_page_baseline_only_shrinks():
    page = (ROOT / PAGE).read_text(encoding='utf-8').replace('## Tested by', '## Tests')
    files = {**{f: (ROOT / f).read_text(encoding='utf-8') for f in ('examples/README.md', 'docs/examples/capabilities.toml')}, PAGE: page, pages.BASELINE: '# none\n'}
    with repo(files, commit=True) as root:
        found, _ = pages.check(root)
        (root / pages.BASELINE).write_text('\n'.join(found) + '\n', encoding='utf-8')
        with contextlib.redirect_stdout(io.StringIO()) as out:
            assert pages.main(['--root', str(root)]) is False, out.getvalue()
            assert pages.main(['--root', str(root), '--base', 'HEAD']) is True
            (root / pages.BASELINE).write_text('\n'.join(found) + '\nold: one\n', encoding='utf-8')
            assert pages.main(['--root', str(root)]) is True
        assert 'mend the page instead' in out.getvalue() and 'take this line out' in out.getvalue()


# ── check-coverage-map ───────────────────────────────────────────────────────────────────────────────────────────
MAPPED = {'mkdocs.yml': 'nav:\n  - A: docs/guide/a.md\n  - B: docs/guide/b.md\nplugins:\n', 'Cargo.toml': '',
          'docs/guide/a.md': '# A\n\nIt does this.\n', 'docs/guide/b.md': '# B\n\nAdded in v2.3.0.\n', 'CLA.md': 'x',
          'docs/coverage-map.toml': '[page]\n"docs/guide/a.md" = { state = "refreshed", fate = "kept" }\n'
                                    '"docs/guide/b.md" = { state = "old", fate = "merged", into = ["docs/develop/c.md"] }\n'
                                    '[planned]\n"docs/develop/c.md" = "c"\n[rustdoc]\nmycelium = "old"\n'}


def map_problems(change=(), drop=(), final=False, base=None, **files):
    table = MAPPED['docs/coverage-map.toml']
    for old, new in change:
        assert old in table, old
        table = table.replace(old, new)
    before = coverage.OUTSIDE
    coverage.OUTSIDE = {'CLA.md': 'a legal text'}
    try:
        with repo(MAPPED, commit=True) as root:
            (root / coverage.MAP).write_text(table, encoding='utf-8')
            for f, t in files.items():
                p = root / f.replace('__', '/').replace('_dot_', '.')
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(t, encoding='utf-8')
            for f in drop:
                (root / f).unlink()
            return coverage.check(root, final, base)[0]
    finally:
        coverage.OUTSIDE = before


B_ROW = ('"docs/guide/b.md" = { state = "old", fate = "merged", into = ["docs/develop/c.md"] }\n', '')


@case
def a_true_map_passes():
    assert not map_problems(), map_problems()


@case
def a_page_without_a_row_fails():
    has(map_problems(docs__guide__new_dot_md='# N\n'), 'docs/guide/new.md: a reader page with no row')


@case
def a_file_in_neither_list_fails():
    has(map_problems(notes__x_dot_md='# N\n'), 'notes/x.md: neither a reader page nor excluded')


@case
def a_destination_nobody_plans_fails():
    has(map_problems([('into = ["docs/develop/c.md"]', 'into = ["docs/develop/d.md"]')]), 'neither a file nor in [planned]')


@case
def a_refreshed_page_with_history_fails():
    has(map_problems([('"docs/guide/b.md" = { state = "old", fate = "merged", into = ["docs/develop/c.md"] }', '"docs/guide/b.md" = { state = "refreshed", fate = "kept" }')]),
        'has history at line 3')


@case
def a_merged_page_that_is_still_there_fails():
    has(map_problems([('state = "old", fate = "merged"', 'state = "refreshed", fate = "merged"')]), 'and the file is still there')


@case
def a_merged_page_may_go_and_its_row_stays():
    change = [('state = "old", fate = "merged"', 'state = "refreshed", fate = "merged"'), ('"docs/develop/c.md" = "c"', ''),
              ('[planned]', '"docs/develop/c.md" = { state = "refreshed", fate = "new" }\n[planned]')]
    nav = MAPPED['mkdocs.yml'].replace('docs/guide/b.md', 'docs/develop/c.md')
    done = dict(drop=['docs/guide/b.md'], docs__develop__c_dot_md='# C\n', mkdocs_dot_yml=nav)
    assert not map_problems(change, **done), map_problems(change, **done)
    has(map_problems([*change, (B_ROW[0].replace('"old"', '"refreshed"'), '')], base='HEAD', **done), 'a page that goes keeps its row')


@case
def a_page_outside_the_nav_says_why():
    nav = MAPPED['mkdocs.yml'].replace('  - A: docs/guide/a.md\n', '')
    has(map_problems(mkdocs_dot_yml=nav), 'docs/guide/a.md: is not in mkdocs.yml\'s nav')
    has(map_problems([('fate = "kept" }', 'fate = "kept", off_site = "x" }')], mkdocs_dot_yml=nav), 'off_site gives no reason')
    assert not map_problems([('fate = "kept" }', 'fate = "kept", off_site = "read in the repository" }')], mkdocs_dot_yml=nav)


@case
def a_refreshed_page_does_not_go_back_without_a_reason():
    row = ('"docs/guide/a.md" = { state = "refreshed", fate = "kept" }', '"docs/guide/a.md" = { state = "old", fate = "kept" }')
    has(map_problems([row], base='HEAD'), 'was refreshed at HEAD and is old now')
    assert not map_problems([(row[0], row[1].replace(' }', ', reopened = "the feature changed shape" }'))], base='HEAD')


@case
def final_wants_every_row_refreshed():
    has(map_problems(final=True), 'docs/guide/b.md: is not refreshed')
    has(map_problems(final=True), '[rustdoc] mycelium: is not refreshed')


@case
def the_map_of_the_repository_is_true():
    problems, _ = coverage.check(ROOT)
    assert not problems, problems


# ── check-capabilities ───────────────────────────────────────────────────────────────────────────────────────────
CAPS = (ROOT / 'docs/examples/capabilities.toml').read_text(encoding='utf-8')


def caps_problems(old=None, new='', final=False, **files):
    """The gate over a copy of what it reads, with one replacement in the list, or one file changed by a function."""
    assert old is None or old in CAPS, old
    with tempfile.TemporaryDirectory() as d:
        root = Path(d).resolve()
        wanted = ['examples/README.md', 'docs/features/registry.toml', 'docs/reference/capabilities.md', 'Cargo.toml', 'src/main.rs',
                  'mycelium-py/src/mycelium/agent.py', 'mycelium-ts/src/agent.ts']
        wanted += [p.relative_to(ROOT).as_posix() for g in ('src/agent/http/**/*.rs', 'mycelium-*/Cargo.toml', 'mycelium-*/src/http.rs', 'docs/examples/*.md')
                   for p in ROOT.glob(g)]
        wanted += [p.relative_to(ROOT).as_posix() for p in ROOT.glob('mycelium-*/src/**/*.rs') if re.search(r'\.(?:route|gated|public)\(', p.read_text(encoding='utf-8'))]
        for f in dict.fromkeys(wanted):
            (root / f).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / f, root / f)
        for f, change in files.items():
            p = root / f.replace('__', '/').replace('_dot_', '.').replace('_dash_', '-')
            before = p.read_text(encoding='utf-8')
            after = change(before)
            assert after != before, f
            p.write_text(after, encoding='utf-8')
        (root / 'docs/examples/capabilities.toml').write_text(CAPS if old is None else CAPS.replace(old, new), encoding='utf-8')
        return capabilities.check(root, final)[0]


@case
def the_capability_list_is_complete():
    assert not caps_problems(), caps_problems()


@case
def a_new_subcommand_route_or_method_needs_a_row():
    has(caps_problems(src__main_dot_rs=lambda t: t.replace('Some("rules")', 'Some("planted") | Some("rules")')), 'cli:planted is on no row')
    has(caps_problems(src__agent__http__mod_dot_rs=lambda t: t.replace('.route("/mcp/provide",', '.route("/planted", get(x))\n        .route("/mcp/provide",')), 'route:/gateway/planted is on no row')
    has(caps_problems(**{'mycelium_dash_py__src__mycelium__agent_dot_py': lambda t: t.replace('    def resolve_capability(', '    def planted(self): ...\n    def resolve_capability(')}), 'py:planted is on no row')
    has(caps_problems(**{'mycelium_dash_ts__src__agent_dot_ts': lambda t: t.replace('  async health(', '  async planted(): Promise<void> {}\n  async health(')}), 'ts:planted is on no row')


@case
def a_feature_without_a_row_fails():
    has(caps_problems(', features = ["contract-net"]'), 'feature contract-net is on no row')


@case
def a_surface_that_matches_nothing_or_two_rows_fails():
    has(caps_problems('"cli:init"', '"cli:start"'), 'ST3: cli:start matches nothing')
    has(caps_problems('"cli:init"', '"cli:init", "cli:doctor"'), 'cli:doctor is on ST3 too')


@case
def an_example_that_does_not_exist_fails():
    has(caps_problems('examples = ["redistribution_cn"]', 'examples = ["planted"]'), 'example planted is neither')
    has(caps_problems('examples = ["redistribution_cn"]', 'examples = []'), 'AG7: names an example, or says why')


@case
def a_planned_example_that_exists_or_shows_nothing_fails():
    has(caps_problems('[planned]\n', '[planned]\nredistribution_cn = "x"\n'), '[planned] redistribution_cn exists')
    has(caps_problems('[planned]\n', '[planned]\nnobody = "x"\n'), '[planned] nobody shows nothing')


@case
def the_capability_page_is_made_from_the_list():
    has(caps_problems('The contract net: announce', 'Offers: announce'), 'run python3 scripts/check-capabilities.py --write')


@case
def final_wants_every_capability_on_a_page():
    # A capability and an example of the case's own, so that it does not depend on which ones are still missing.
    planted = ('\nEX99 = { chapter = 10, name = "Planted", examples = ["planted_example"] }\n\n'
               '[planned]\nplanted_example = "an example nobody has written"\n')
    problems = caps_problems('\n[planned]\n', planted, final=True)
    has(problems, 'EX99: no example page shows it')
    has(problems, '[planned] planted_example is not written')
    assert not any('planted_example is not written' in p for p in caps_problems('\n[planned]\n', planted)), 'only at the end'


# ── scene-to-mermaid ─────────────────────────────────────────────────────────────────────────────────────────────
def figure(*args):
    return subprocess.run(['node', str(ROOT / 'scripts/scene-to-mermaid.mjs'), *args], capture_output=True, text=True)


@case
def the_scene_helper_writes_a_scene():
    text = subprocess.run([sys.executable, str(ROOT / 'docs/templates/scene.py')], capture_output=True, text=True, check=True).stdout
    with tempfile.TemporaryDirectory() as d:
        p = Path(d) / 'x.scene.jsonl'
        p.write_text(text, encoding='utf-8')
        r = subprocess.run(['node', str(ROOT / 'docs/assets/viz/generic.test.mjs'), str(p)], capture_output=True, text=True)
    assert r.returncode == 0, r.stdout


@case
def every_figure_is_its_scenes():
    r = figure('--check')
    assert r.returncode == 0, r.stdout + r.stderr


@case
def a_figure_that_differs_fails():
    text = (ROOT / PAGE).read_text(encoding='utf-8')
    with tempfile.TemporaryDirectory() as d:
        p = Path(d) / 'x.md'
        p.write_text(text.replace('① announce', '① say'), encoding='utf-8')
        r = figure('--check', str(p))
        assert r.returncode == 1 and 'not its scene' in r.stdout, r.stdout
        assert figure('--write', str(p)).returncode == 0 and p.read_text(encoding='utf-8') == text
        p.write_text(text.replace('```mermaid', '```text'), encoding='utf-8')
        r = figure('--check', str(p))
        assert r.returncode == 1 and 'no ```mermaid fence follows' in r.stdout, r.stdout


if __name__ == '__main__':
    if sys.argv[1:] == ['--list']:
        for name in CASES:
            print(f'@@case-list@@ {SUITE}::{name}')
        sys.exit(0)
    failed = []
    for name, fn in CASES.items():
        print(f'@@case@@ {SUITE}::{name}', flush=True)
        try:
            fn()
        except Exception as e:  # each case is run, and every failure is shown
            failed.append(name)
            print(f'FAIL {name}: {type(e).__name__}: {str(e)[:1500]}')
    print(f'test-docs-site-gates: {len(CASES) - len(failed)} of {len(CASES)} cases passed')
    sys.exit(bool(failed))
