"""Tests for the outlinks extension. Run from the repository root: python3 -m pytest docs/ext -v

The unit tests give the page path through the extension's `page` setting. The two build tests run each generator
strictly on a small repository whose docs/guide/README.md links the root README the way the guide does
(`../../README.md`); they need both generators installed (docs/requirements-docs.txt pins them).
"""
import os
import shutil
import subprocess
import sys
import textwrap

import markdown
import pytest

import outlinks

BLOB = 'https://example.test/blob/'
RAW = 'https://example.test/raw/'
HERE = os.path.dirname(os.path.abspath(__file__))

FILES = (
    'README.md', 'src/lib.rs', 'examples/README.md', 'docs/README.md', 'docs/guide/README.md',
    'docs/examples/microgrid.md', 'docs/themes/audit.md', 'docs/assets/x.png', 'logo.png',
)


@pytest.fixture
def repo(tmp_path):
    root = tmp_path / 'repo'
    for p in FILES:
        (root / p).parent.mkdir(parents=True, exist_ok=True)
        (root / p).write_text('x')
    (tmp_path / 'outside.txt').write_text('x')  # beside the repository, not in it
    return root


def render(repo, page, text, **cfg):
    ext = outlinks.makeExtension(base_url=BLOB, raw_url=RAW, ref='REF', root=str(repo), docs_dir='docs', page=page,
                                 **cfg)
    return markdown.Markdown(extensions=['md_in_html', ext]).convert(text)


def href(repo, page, link):
    html = render(repo, page, f'[x]({link})')
    start = html.index('href="') + 6
    return html[start:html.index('"', start)]


def test_a_root_file_that_shares_a_path_with_a_docs_page_is_reached(repo):
    # docs/guide/README.md's pattern: README.md exists at the root and under docs/.
    assert href(repo, 'guide/README.md', '../../README.md') == BLOB + 'REF/README.md'
    assert href(repo, 'guide/README.md', '../../src/lib.rs') == BLOB + 'REF/src/lib.rs'
    assert href(repo, 'themes/audit.md', '../../examples/README.md') == BLOB + 'REF/examples/README.md'


def test_a_link_that_resolves_inside_docs_is_left_alone(repo):
    assert href(repo, 'guide/README.md', '../README.md') == '../README.md'
    assert href(repo, 'themes/audit.md', '../examples/microgrid.md') == '../examples/microgrid.md'
    assert href(repo, 'themes/audit.md', 'audit.md') == 'audit.md'
    assert href(repo, 'themes/audit.md', '#in-brief') == '#in-brief'
    # No "../" at all, though src/lib.rs exists at the root: from a page it names docs/src/lib.rs.
    assert href(repo, 'site-index.md', 'src/lib.rs') == 'src/lib.rs'


def test_too_few_dot_dots_are_left_for_the_generator_not_rewritten(repo):
    # One "../" short of the root: docs/src/lib.rs, inside docs/, so the generator's check sees it.
    assert href(repo, 'themes/audit.md', '../src/lib.rs') == '../src/lib.rs'
    # docs/examples/README.md does not exist; the root examples/README.md does. Still not rewritten.
    assert href(repo, 'themes/audit.md', '../examples/README.md') == '../examples/README.md'


def test_too_many_dot_dots_are_left_alone(repo):
    assert href(repo, 'themes/audit.md', '../../../src/lib.rs') == '../../../src/lib.rs'
    # A file that exists, but outside the repository.
    assert href(repo, 'themes/audit.md', '../../../outside.txt') == '../../../outside.txt'


def test_fragment_query_and_a_leading_dot_slash_are_handled(repo):
    assert href(repo, 'themes/audit.md', '../../src/lib.rs#L10') == BLOB + 'REF/src/lib.rs#L10'
    assert href(repo, 'themes/audit.md', '../../src/lib.rs?plain=1#L3') == BLOB + 'REF/src/lib.rs?plain=1#L3'
    assert href(repo, 'themes/audit.md', './../../src/lib.rs') == BLOB + 'REF/src/lib.rs'


def test_missing_absolute_and_external_links_are_left_alone(repo):
    assert href(repo, 'themes/audit.md', '../../src/nosuchfile.rs') == '../../src/nosuchfile.rs'
    assert href(repo, 'themes/audit.md', '/src/lib.rs') == '/src/lib.rs'
    assert href(repo, 'themes/audit.md', 'https://example.org/src/lib.rs') == 'https://example.org/src/lib.rs'


def test_images_point_at_raw_and_raw_html_is_rewritten(repo):
    html = render(repo, 'themes/audit.md', '![logo](../../logo.png)')
    assert f'src="{RAW}REF/logo.png"' in html
    html = render(repo, 'themes/audit.md', '![x](../assets/x.png)')
    assert 'src="../assets/x.png"' in html
    html = render(repo, 'themes/audit.md', 'Text <a href="../../src/lib.rs">lib</a> and <img src="../../logo.png">.')
    assert f'href="{BLOB}REF/src/lib.rs"' in html and f'src="{RAW}REF/logo.png"' in html
    html = render(repo, 'themes/audit.md', '<div markdown>\n<a href="../../README.md">r</a>\n</div>')
    assert f'href="{BLOB}REF/README.md"' in html


def test_with_no_page_path_nothing_is_rewritten(repo):
    ext = outlinks.makeExtension(base_url=BLOB, root=str(repo))
    assert '../../src/lib.rs' in markdown.markdown('[x](../../src/lib.rs)', extensions=[ext])


def test_the_ref_comes_from_the_environment_then_main(repo, monkeypatch):
    def plain(page, link):
        ext = outlinks.makeExtension(base_url=BLOB, root=str(repo), page=page)
        html = markdown.markdown(f'[x]({link})', extensions=[ext])
        return html[html.index('href="') + 6:html.index('">')]
    monkeypatch.delenv('MYCELIUM_DOCS_REF', raising=False)
    assert plain('themes/audit.md', '../../src/lib.rs') == BLOB + 'main/src/lib.rs'
    monkeypatch.setenv('MYCELIUM_DOCS_REF', 'abc123')
    assert plain('themes/audit.md', '../../src/lib.rs') == BLOB + 'abc123/src/lib.rs'


def build(repo, tool):
    """Build `repo` strictly with `tool`; return the guide page's HTML."""
    (repo / 'docs' / 'guide' / 'README.md').write_text(textwrap.dedent('''\
        # Guide

        [the root README](../../README.md), [the library](../../src/lib.rs), [the docs map](../README.md).
        '''))
    (repo / 'docs' / 'README.md').write_text('# Docs\n')
    (repo / 'mkdocs.yml').write_text(textwrap.dedent('''\
        site_name: probe
        docs_dir: docs
        site_dir: site
        nav:
          - Docs: README.md
          - Guide: guide/README.md
        exclude_docs: |
          /examples/
          /themes/
          /assets/
        theme:
          name: material
        markdown_extensions:
          - outlinks:
              base_url: https://example.test/blob
              ref: REF
        '''))
    env = dict(os.environ, PYTHONPATH=HERE, NO_MKDOCS_2_WARNING='1')
    cmd = [tool, 'build', '--strict'] + (['-f', 'mkdocs.yml'] if tool == 'zensical' else [])
    r = subprocess.run(cmd, cwd=repo, env=env, capture_output=True, text=True)
    assert r.returncode == 0, r.stdout + r.stderr
    return (repo / 'site' / 'guide' / 'index.html').read_text()


@pytest.mark.parametrize('tool', ['mkdocs', 'zensical'])
def test_both_generators_send_the_guides_root_readme_link_to_github(repo, tool):
    exe = shutil.which(tool) or os.path.join(os.path.dirname(sys.executable), tool)
    assert os.path.exists(exe), f'{tool} is not installed: pip install -r docs/requirements-docs.txt'
    html = build(repo, exe)
    assert 'href="https://example.test/blob/REF/README.md"' in html
    assert 'href="https://example.test/blob/REF/src/lib.rs"' in html
    assert 'https://example.test/blob/REF/docs' not in html  # ../README.md stays a page link
