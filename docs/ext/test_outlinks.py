"""Tests for the outlinks extension. Run from the repository root: python3 -m pytest docs/ext -v

The unit tests give the page path through the extension's `page` setting. The two build tests run each generator
strictly on a small repository (docs/README.md excluded, as on the real site): GitHub URLs at main and a
page-relative `../../src/lib.rs` pass and reach GitHub at the ref, a GitHub URL to a missing file fails the build, and
a relative `.md` link that climbs out of docs/ fails under Zensical. They need both generators installed (docs/requirements-docs.txt).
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


def test_a_github_url_at_main_is_checked_and_pinned(repo):
    assert href(repo, 'themes/audit.md', BLOB + 'main/README.md') == BLOB + 'REF/README.md'
    assert href(repo, 'themes/audit.md', BLOB + 'main/examples/README.md?plain=1#run') == \
        BLOB + 'REF/examples/README.md?plain=1#run'
    assert href(repo, 'themes/audit.md', BLOB + 'main/src') == BLOB + 'REF/src'
    assert f'src="{RAW}REF/logo.png"' in render(repo, 'themes/audit.md', f'![logo]({RAW}main/logo.png)')
    assert f'href="{BLOB}REF/README.md"' in render(repo, 'themes/audit.md', f'<a href="{BLOB}main/README.md">r</a>')
    # Another ref, or another repository, is left as written.
    assert href(repo, 'themes/audit.md', BLOB + 'v2.44.0/README.md') == BLOB + 'v2.44.0/README.md'
    assert href(repo, 'themes/audit.md', 'https://example.org/blob/main/README.md') == \
        'https://example.org/blob/main/README.md'


@pytest.mark.parametrize('path', ['no-such-file.md', '../outside.txt', '', '#x'])
def test_a_github_url_at_main_that_names_no_repository_file_fails(repo, path):
    with pytest.raises(outlinks.OutLinkError):
        render(repo, 'themes/audit.md', f'[x]({BLOB}main/{path})')


def test_a_github_url_needs_no_page_path(repo):
    ext = outlinks.makeExtension(base_url=BLOB, ref='REF', root=str(repo))
    assert BLOB + 'REF/README.md' in markdown.markdown(f'[x]({BLOB}main/README.md)', extensions=[ext])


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


def build(repo, tool, body):
    """Build `repo` strictly with `tool`, its guide page holding `body`; return (exit code, output, guide HTML).

    docs/README.md exists but is excluded from the site, as the real mkdocs.yml excludes it: a relative link that
    climbs out of docs/ to the root README cannot then pass by matching a same-named page under docs/."""
    exe = shutil.which(tool) or os.path.join(os.path.dirname(sys.executable), tool)
    assert os.path.exists(exe), f'{tool} is not installed: pip install -r docs/requirements-docs.txt'
    (repo / 'docs' / 'guide' / 'README.md').write_text('# Guide\n\n' + body + '\n')
    (repo / 'docs' / 'guide' / 'other.md').write_text('# Other\n')
    (repo / 'mkdocs.yml').write_text(textwrap.dedent('''\
        site_name: probe
        docs_dir: docs
        site_dir: site
        nav:
          - Guide: guide/README.md
          - Other: guide/other.md
        exclude_docs: |
          /README.md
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
    cmd = [exe, 'build', '--strict'] + (['-f', 'mkdocs.yml'] if tool == 'zensical' else [])
    r = subprocess.run(cmd, cwd=repo, env=env, capture_output=True, text=True)
    page = repo / 'site' / 'guide' / 'index.html'
    return r.returncode, r.stdout + r.stderr, page.read_text() if r.returncode == 0 else ''


@pytest.mark.parametrize('tool', ['mkdocs', 'zensical'])
def test_both_generators_pin_github_urls_and_rewrite_relative_files(repo, tool):
    code, out, html = build(repo, tool, '[the root README](https://example.test/blob/main/README.md), '
                                        '[run one](https://example.test/blob/main/examples/README.md#run), '
                                        '[the library](../../src/lib.rs), [another page](other.md).')
    assert code == 0, out
    assert 'href="https://example.test/blob/REF/README.md"' in html
    assert 'href="https://example.test/blob/REF/examples/README.md#run"' in html
    assert 'href="https://example.test/blob/REF/src/lib.rs"' in html
    assert 'href="other/"' in html  # a page link stays the generator's


@pytest.mark.parametrize('tool', ['mkdocs', 'zensical'])
def test_a_github_url_to_a_missing_file_fails_the_build(repo, tool):
    code, out, _ = build(repo, tool, '[nothing](https://example.test/blob/main/no-such-file.md)')
    assert code != 0, out
    assert 'no-such-file.md' in out


def test_a_relative_md_link_out_of_docs_fails_under_zensical(repo):
    # The documented limit: Zensical checks the Markdown source before any extension runs, clamps the ../ at docs/,
    # and finds no docs/README.md page. Repository Markdown outside docs/ is linked by its GitHub URL instead.
    code, out, _ = build(repo, 'zensical', '[the root README](../../README.md)')
    assert code != 0, out
