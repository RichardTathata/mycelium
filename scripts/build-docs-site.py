#!/usr/bin/env python3
"""Build the documentation site from the repository's own Markdown.

    python3 scripts/build-docs-site.py                stage, then build strictly with Zensical into site/
    python3 scripts/build-docs-site.py --serve        the same, then serve it on 127.0.0.1:8000
    python3 scripts/build-docs-site.py --stage-only   stage and check only: no packages needed (make check, CI)
    python3 scripts/build-docs-site.py --generator mkdocs --out DIR    build with the fallback generator

Pages keep the links GitHub reads, relative to the file and anywhere in the repository. A site generator sees one
directory of pages, so the build copies the pages that mkdocs.yml's `nav` names into `.docs-stage/` and maps them:

  * `nav` holds repository paths. `docs/x.md` is served at `x/`; any other file, such as `examples/README.md`, at
    `repo/examples/`. An `.html` page under docs/ that a page links (a deck, a manual) is served as it is.
  * A link to a page of the site becomes a link inside the site. Its anchor must be one of GitHub's for that page.
  * A link to any other repository file becomes a link to that file on GitHub, at the commit that is built.
    `https://github.com/RichardTathata/mycelium/blob/main/…` is read the same way.
  * A link to a path that is not in the repository, or to an anchor that is not on the page, fails the build, unless
    it is in scripts/docs-site-links-baseline.txt. That list only shrinks: an entry that is mended fails too.

Each heading gets GitHub's anchor. Lists and tables are laid out as Python-Markdown needs them (four spaces a level,
a blank line before); what GitHub draws is what the site draws. PyYAML is not needed: `nav` is read line by line.
"""
from __future__ import annotations

import argparse
import hashlib
import importlib.util
import os
import posixpath
import re
import shutil
import subprocess
import sys
import urllib.request
from pathlib import Path
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parents[1]
GITHUB = 'https://github.com/RichardTathata/mycelium'
MERMAID, MERMAID_SHA256 = '12.4.1', '9b5293fd4b93ee841010d1089147c585d2a29a7f9605070d2a0d8d3c32f90820'
STAGE = '.docs-stage'
MARKER = '.made-by-build-docs-site'
BASELINE = 'scripts/docs-site-links-baseline.txt'
ASSET_DIRS = ('docs/assets', 'docs/stylesheets', 'docs/examples/scenes', 'docs/examples/traces')
IMAGES = ('.svg', '.png', '.jpg', '.jpeg', '.gif')

_spec = importlib.util.spec_from_file_location('front_doors', ROOT / 'scripts/check-front-doors.py')
_front = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_front)
slugs = _front.slugs

NAV_ENTRY = re.compile(r'^(\s*- (?:(?:"[^"]*"|[^:"]+): )?)(\S+\.md)\s*$')
FENCE = re.compile(r'^(\s*(?:>\s*)*)(`{3,}|~{3,})')
LINK = re.compile(r'''(!?)\[((?:[^\[\]]|\[[^\]]*\])*)\]\(\s*(<[^>]*>|[^\s)]+)((?:\s+(?:"[^"]*"|'[^']*'|\([^)]*\)))?)\s*\)''')
BY_NAME = re.compile(r'(?<![\]\w\\])\[((?:[^\[\]]|\[[^\]]*\])+)\]\[([^\[\]]*)\]')
REFERENCE = re.compile(r'^(\s{0,3}\[[^\]]+\]:\s*)(\S+)(.*)$', re.M)
RAW = re.compile(r'(<(?:a|img)\b[^>]*?\s(?:href|src)\s*=\s*)(?:(["\'])([^"\']*)\2|([^\s"\'>]+))', re.I)
HTML_ID = re.compile(r'<(?:a|div)\b[^>]*?\sid="([^"]+)"')
HEADING = re.compile(r'^(#{1,6}\s+.*?)\s*#*\s*$')
ITEM = re.compile(r'^(\s*)([-*+]|\d{1,9}[.)])(\s+)(?=\S)')


def nav_pages(config: str) -> list[str]:
    """The repository paths in mkdocs.yml's nav, in order."""
    out, inside = [], False
    for line in config.splitlines():
        if re.match(r'^nav:', line):
            inside = True
        elif inside and re.match(r'^\S', line):
            break
        elif inside and (m := NAV_ENTRY.match(line)):
            out.append(m.group(2))
    return out


def staged(path: str) -> str:
    """Where a repository file goes in the stage."""
    if path == 'docs/README.md':  # docs/index.md is the site's home
        return 'documentation-map.md'
    return path[len('docs/'):] if path.startswith('docs/') else f'repo/{path}'


SPAN = re.compile(r'(?<!`)(`+)(?!`).+?(?<!`)\1(?!`)|<!--.*?-->', re.S)


def outside_code(block: str, fn) -> str:
    """Apply fn to a paragraph with its code spans and comments masked (a link's text may hold one, so they are not cut out)."""
    spans: list[str] = []

    def mask(m):
        spans.append(m.group(0))
        return f'\x00{len(spans) - 1}\x00'
    return re.sub(r'\x00(\d+)\x00', lambda m: spans[int(m.group(1))], fn(SPAN.sub(mask, block)))


class Stage:
    def __init__(self, root: Path, pages: list[str], ref: str):
        self.root, self.ref, self.pages = root, ref, set(pages)
        self.problems: list[str] = []
        self._slugs: dict[str, set[str]] = {}
        self.files: set[str] = set()  # images to copy beside the pages
        self.html: set[str] = set()   # self-contained .html pages under docs/ that a page links

    def anchors(self, page: str) -> set[str]:
        if page not in self._slugs:
            text = (self.root / page).read_text(encoding='utf-8')
            self._slugs[page] = {a.lower() for a in slugs(text) | set(HTML_ID.findall(text))}
        return self._slugs[page]

    def target(self, page: str, href: str, image: bool) -> str:
        """The link to write in the staged page for `href` in the repository's page."""
        at_main = f'{GITHUB}/blob/main/'
        raw_main = GITHUB.replace('github.com', 'raw.githubusercontent.com') + '/main/'
        absolute = next((p for p in (at_main, f'{GITHUB}/tree/main/', raw_main) if href.startswith(p)), None)
        if not absolute and (re.match(r'^[a-z][a-z0-9+.-]*:|^//', href, re.I) or not href):
            return href
        if href.startswith('/'):
            self.problems.append(f'{page}: {href}: a link from the root; write it from the page')
            return href
        path, _, anchor = (href[len(absolute):] if absolute else href).partition('#')
        path, _, query = path.partition('?')
        here = '' if absolute else posixpath.dirname(page)
        repo = posixpath.normpath(posixpath.join(here, unquote(path))) if path else page
        full = self.root / repo
        if repo.startswith('..') or not full.exists():
            self.problems.append(f'{page}: {href}: no such file')
            return href
        if full.is_dir() and f'{repo}/README.md' in self.pages:
            repo = f'{repo}/README.md'
        if repo in self.pages:
            if anchor and repo.endswith('.md') and unquote(anchor).lower() not in self.anchors(repo):
                self.problems.append(f'{page}: {href}: no such anchor')
                anchor = ''
            if repo == page:
                return f'#{anchor}' if anchor else posixpath.basename(staged(page))
            rel = posixpath.relpath(staged(repo), posixpath.dirname(staged(page)) or '.')
            return rel + (f'#{anchor}' if anchor else '')
        if image and repo.endswith(IMAGES):
            self.files.add(repo)
            return posixpath.relpath(staged(repo), posixpath.dirname(staged(page)) or '.')
        if repo.startswith('docs/') and repo.endswith('.html') and not repo.startswith('docs/wiki/'):
            self.html.add(repo)
            return posixpath.relpath(staged(repo), posixpath.dirname(staged(page)) or '.') + (f'#{anchor}' if anchor else '')
        if anchor and repo.endswith('.md') and unquote(anchor).lower() not in self.anchors(repo):
            self.problems.append(f'{page}: {href}: no such anchor')
        elif (at := re.fullmatch(r'L(\d+)(?:-L(\d+))?', anchor)) and full.is_file():
            if int(at[2] or at[1]) > len(full.read_text(encoding='utf-8', errors='replace').splitlines()):
                self.problems.append(f'{page}: {href}: the file has no such line')
        kind = 'tree' if full.is_dir() else 'blob'
        return f'{GITHUB}/{kind}/{self.ref}/{repo}' + (f'?{query}' if query else '') + (f'#{anchor}' if anchor else '')

    def links(self, page: str, block: str, names: frozenset[str] = frozenset()) -> str:
        """Every link of a paragraph, its text over several lines or not. `names`: what the page's `[name]: target` lines define."""
        def one(m):
            text = LINK.sub(one, m[2]) if '](' in m[2] else m[2]  # a picture inside a link
            return f'{m[1]}[{text}]({self.target(page, m[3].strip("<>"), bool(m[1]))}{m[4]})'

        def fn(s):
            s = LINK.sub(one, s)
            for m in BY_NAME.finditer(s):
                if (m[2] or m[1]).strip().lower() not in names:
                    self.problems.append(f'{page}: [{m[1]}][{m[2]}]: no line defines that name')
            s = REFERENCE.sub(lambda m: m[1] + self.target(page, m[2], False) + m[3], s)
            return RAW.sub(lambda m: f'{m[1]}"{self.html_target(page, m)}"', s)
        return outside_code(block, fn)

    def html_target(self, page: str, m) -> str:
        """Raw HTML is not adjusted to the built page's address by a generator, so a page link is written as built."""
        new = self.target(page, m[4] or m[3] or '', m[1].lower().startswith('<img'))
        if re.match(r'^[a-z]+:|^#|^/', new, re.I) or not new:
            return new
        built = lambda p: re.sub(r'(^|/)(README|index)$', r'\1', p[:-3]) if p.endswith('.md') else p
        path, _, anchor = new.partition('#')
        src = staged(page)
        at = built(src) if src.endswith('.md') else posixpath.dirname(src)
        to = built(posixpath.normpath(posixpath.join(posixpath.dirname(src), path)))
        rel = posixpath.relpath(to or '.', at or '.')
        return rel + ('/' if path.endswith('.md') else '') + (f'#{anchor}' if anchor else '')

    def markdown(self, page: str) -> str:
        lines = (self.root / page).read_text(encoding='utf-8').splitlines()
        out: list[str] = []
        seen: dict[str, int] = {}
        block: list[str] = []  # the paragraph being read
        names = frozenset(m[1].strip().lower() for l in lines if (m := re.match(r'\s{0,3}\[([^\]]+)\]:\s*\S', l)))

        def close():
            for line in self.links(page, '\n'.join(block), names).split('\n') if block else []:
                if (h := HEADING.match(line)) and not re.search(r'\{[^}]*#[^}]*\}$', line):
                    one = next(iter(slugs(re.sub(r'<a\s+(?:id|name)="[^"]*"', '<a', line))), '')
                    k = seen.get(one, 0)
                    seen[one] = k + 1
                    line = f'{h[1]} {{ #{one if not k else f"{one}-{k}"} }}' if one else line
                out.append(line)
            block.clear()

        fence, comment, front = None, False, bool(lines) and lines[0] == '---'
        head: list[str] = []  # the front matter, as it is
        for n, line in enumerate(lines):
            m = FENCE.match(line)
            if front:
                head.append(line)
                front = not (n and line == '---')
            elif fence:
                out.append(line)
                if m and m[2].startswith(fence) and line.strip(' >') == m[2]:
                    fence = None
            elif m:
                close()
                out.append(line)
                fence = m[2]
            elif comment or line.lstrip().startswith('<!--') and '-->' not in line:
                close()
                out.append(line)
                comment = '-->' not in line
            elif re.fullmatch(r'\s*<!--.*-->\s*', line):
                close()  # a comment alone on its line; one with text after it is read with its paragraph
                out.append(line)
            elif not line.strip():
                close()
                out.append(line)
            else:
                block.append(line)
        close()
        return '\n'.join(head + relist(out)) + '\n'


def relist(lines: list[str]) -> list[str]:
    """GitHub's list and table layout as Python-Markdown's: four spaces for each level, a blank line before."""
    out: list[str] = []
    stack: list[tuple[int, int]] = []  # (the marker's column, the content's column) of each open item
    fence = None
    blank = True
    for line in lines:
        indent = len(line) - len(line.lstrip(' '))
        m = FENCE.match(line)
        if not line.strip():
            out.append(line)
            blank = True
            continue
        item = None if fence else ITEM.match(line)
        if not fence:
            if item:
                while stack and indent < stack[-1][1] and not (indent == stack[-1][0]):
                    stack.pop()
                sibling = bool(stack) and indent == stack[-1][0]
                if sibling:
                    stack.pop()
                if not blank and not sibling and not stack and out and not out[-1].lstrip().startswith('>'):
                    out.append('')  # a list right under a paragraph
                depth = len(stack)
                stack.append((indent, item.end()))
                out.append(' ' * (4 * depth) + item[2] + ' ' + line[item.end():])
                blank = False
                continue
            if stack and indent < stack[-1][1]:
                if blank:
                    while stack and indent < stack[-1][1]:
                        stack.pop()
                elif indent == 0 and (line.startswith(('#', '|', '>', '<', '```', '~~~'))):
                    stack = []
            if line.lstrip().startswith('|') and not blank and out and not out[-1].lstrip().startswith(('|', '>')):
                out.append('')  # a table right under a paragraph
        if stack:
            base = stack[-1][1]
            line = ' ' * (4 * len(stack) + max(0, indent - base)) + line.lstrip(' ')
        if m:
            if fence and m[2].startswith(fence):
                fence = None
            elif not fence:
                fence = m[2]
        out.append(line)
        blank = False
    return out


def provenance(page: str, ref: str, tag: str) -> str:
    """The line at the foot of every page: the file it is made from, and the commit and release it describes."""
    short = ref[:7] if re.fullmatch(r'[0-9a-f]{40}', ref) else ref
    return (f'\n<p class="page-source"><a href="{GITHUB}/edit/main/{page}">Edit this page</a> · built from '
            f'<a href="{GITHUB}/tree/{ref}">{short}</a>{f" · newest release {tag}" if tag else ""}</p>\n')


def own_mermaid(site: Path) -> None:
    """Serve Mermaid from the site. The theme's script fetches a floating version from another host, from every reader's
    browser; the build fetches one version, checks it, and points the script at it."""
    cache = Path(os.environ.get('XDG_CACHE_HOME', Path.home() / '.cache')) / 'mycelium-docs' / f'mermaid-{MERMAID}.min.js'
    if not cache.is_file():
        with urllib.request.urlopen(f'https://unpkg.com/mermaid@{MERMAID}/dist/mermaid.min.js', timeout=120) as r:
            data = r.read()
        cache.parent.mkdir(parents=True, exist_ok=True)
        part = cache.with_suffix(f'.{os.getpid()}')
        part.write_bytes(data)
        part.replace(cache)
    data = cache.read_bytes()
    if hashlib.sha256(data).hexdigest() != MERMAID_SHA256:
        cache.unlink()
        raise SystemExit(f'mermaid {MERMAID} is not the file this build expects (sha256)')
    (site / 'assets/vendor').mkdir(parents=True, exist_ok=True)
    (site / 'assets/vendor/mermaid.min.js').write_bytes(data)
    found = 0
    for js in site.glob('assets/javascripts/bundle*.js'):
        # `__md_scope` is the site's root, which the theme sets on every page.
        text, n = re.subn(r'"https://unpkg\.com/mermaid@[^"]*"', 'new URL("assets/vendor/mermaid.min.js",__md_scope).href', js.read_text(encoding='utf-8'))
        js.write_text(text, encoding='utf-8')
        found += n
    if not found:
        raise SystemExit('the theme no longer names Mermaid where this build looks for it')


def git(root: Path, *args: str) -> str:
    r = subprocess.run(['git', *args], cwd=root, capture_output=True, text=True)
    return r.stdout.strip() if r.returncode == 0 else ''


def fresh(path: Path) -> None:
    """An empty directory at `path`. Only one that this script made before is removed: it holds the marker."""
    if path.exists():
        if not (path / MARKER).is_file():
            raise SystemExit(f'{path} exists and was not made by this script: move it away first')
        for child in path.iterdir():  # the marker stays to the end, so that a killed run does not block the next
            if child.name == MARKER:
                continue
            shutil.rmtree(child) if child.is_dir() and not child.is_symlink() else child.unlink()
        return
    path.mkdir(parents=True)
    (path / MARKER).write_text('made by scripts/build-docs-site.py\n')


def build_stage(root: Path, out: Path, ref: str, tag: str) -> tuple[list[str], int]:
    """Stage the site; the problems found, and the number of pages."""
    config = (root / 'mkdocs.yml').read_text(encoding='utf-8')
    pages = nav_pages(config)
    problems = [f'mkdocs.yml: nav names {p}, which does not exist' for p in pages if not (root / p).is_file()]
    problems += [f'mkdocs.yml: nav names {p} twice' for p in sorted({p for p in pages if pages.count(p) > 1})]
    pages = [p for p in dict.fromkeys(pages) if (root / p).is_file()]
    fresh(out)
    docs = out / 'docs'
    docs.mkdir()
    stage = Stage(root, pages, ref)
    for page in pages:
        to = docs / staged(page)
        to.parent.mkdir(parents=True, exist_ok=True)
        to.write_text(stage.markdown(page) + provenance(page, ref, tag), encoding='utf-8')
    done: set[str] = set()
    while todo := stage.html - done:  # a deck may link another
        for f in sorted(todo):
            done.add(f)
            (docs / staged(f)).parent.mkdir(parents=True, exist_ok=True)
            text = (root / f).read_text(encoding='utf-8')
            (docs / staged(f)).write_text(RAW.sub(lambda m: m[0] if '${' in m[0] or m[4] else f'{m[1]}"{stage.html_target(f, m)}"', text), encoding='utf-8')
    for d in ASSET_DIRS:
        if (root / d).is_dir():
            shutil.copytree(root / d, docs / staged(d), dirs_exist_ok=True, ignore=shutil.ignore_patterns('*.test.mjs', '*.md', '.*'))
    for f in stage.files:
        (docs / staged(f)).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(root / f, docs / staged(f))
    if (root / 'docs/overrides').is_dir():
        shutil.copytree(root / 'docs/overrides', out / 'overrides')
    config = '\n'.join((m[1] + staged(m[2])) if (m := NAV_ENTRY.match(l)) else l for l in config.splitlines())
    (out / 'mkdocs.yml').write_text(config + '\n', encoding='utf-8')
    return problems + stage.problems, len(pages)


def against_baseline(problems: list[str], baseline: set[str]) -> list[str]:
    """New problems, and baseline entries that are mended."""
    now = set(problems)
    return sorted(now - baseline) + [f'{b}  <- mended: take this line out of {BASELINE}' for b in sorted(baseline - now)]


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('--stage-only', action='store_true')
    ap.add_argument('--serve', action='store_true')
    ap.add_argument('--generator', choices=('zensical', 'mkdocs'), default='zensical')
    ap.add_argument('--out', default='site', help='the built site, relative to the repository root')
    ap.add_argument('--base', help='a git ref: a line of the baseline that it does not have fails')
    ap.add_argument('--root', type=Path, default=ROOT, help=argparse.SUPPRESS)
    a = ap.parse_args(argv)
    root = a.root.resolve()
    ref = os.environ.get('MYCELIUM_DOCS_REF') or git(root, 'rev-parse', 'HEAD') or 'main'
    tag = git(root, 'describe', '--tags', '--abbrev=0', '--match', 'v[0-9]*')
    out = root / STAGE
    problems, n = build_stage(root, out, ref, tag)
    listed = root / BASELINE
    baseline = {l for l in listed.read_text(encoding='utf-8').splitlines() if l and not l.startswith('#')} if listed.exists() else set()
    bad = against_baseline(problems, baseline)
    if a.base:
        before = set(git(root, 'show', f'{a.base}:{BASELINE}').splitlines())
        bad += [f'{b}  <- new in {BASELINE}: mend the link instead' for b in sorted(baseline - before)]
    for p in bad:
        print(p)
    print(f'build-docs-site: {n} pages staged, {len(bad)} problem(s), {len(baseline)} known')
    if bad:
        return 1
    if a.stage_only:
        return 0
    # Each generator writes to the stage's own site/ (Zensical takes no other place); it is moved when it is whole.
    command = [a.generator, 'build', '--strict'] + (['-q'] if a.generator == 'mkdocs' else [])
    r = subprocess.run(command, cwd=out, env={**os.environ, 'NO_MKDOCS_2_WARNING': '1'})
    if r.returncode:
        return r.returncode
    site = root / a.out
    fresh(site)
    shutil.copytree(out / 'site', site, dirs_exist_ok=True)
    own_mermaid(site)
    print(f'built {site}')
    if not a.serve:
        return 0
    print('serving on http://127.0.0.1:8000/ (Ctrl-C to stop)')
    return subprocess.run([sys.executable, '-m', 'http.server', '8000', '--bind', '127.0.0.1', '-d', str(site)]).returncode


if __name__ == '__main__':
    sys.exit(main())
