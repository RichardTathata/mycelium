#!/usr/bin/env python3
"""Every code identifier a wiki page names in backticks is still in the code.

The wiki cites the code rather than paraphrasing it, so a renamed or deleted test, function, constant, type or field
leaves a page pointing at nothing. This gate reads every page under `docs/wiki/` outside the `.log/` trees and the
delivery ledger `dev/history.md` (dated records, exempt) and takes, from each inline code span, the shapes that name a code item:

  * a `snake_case` name with two or more underscores, or an `UPPER_SNAKE` name with one or more (tests, functions,
    constants, flags);
  * a call, `name()` or `Owner::name()`;
  * a path, `Owner::member` or `module::Item` — every segment checked, unless the first is an external crate
    (`std`, `tokio`, any package in `Cargo.lock`) that is not also a local module name (`http` is both: an
    `http::` path is checked);
  * a `CamelCase` name with two or more humps (`GossipAgent`, `KvStore`).

A bare `snake_case` name with one underscore (`group_status`) is not read — most of the wiki's function names, and too
many configuration keys and prose words share the shape — so those stay with `/wiki-lint`'s identifier sweep.

A name resolves when it occurs as a token in the code tree: every tracked file under `src/`, each crate's
directory, `tests/`, `examples/`, `scripts/` and `.github/`, and the `Makefile` — Markdown, the baseline and the gates'
mutation suites (`scripts/test-check-*`) excluded, and in Rust
files whole-line comments excluded, so a page cannot be kept true by another page or by a comment that mentions a
deleted item. That is presence, not resolution to the item the page means: a name reused elsewhere passes.

Report mode: the misses the gate found when it was added are listed in `scripts/identifiers-baseline.txt` as
`<page> <name>`, one per line, and are reported, not failed. A miss not in the baseline fails, and so does a baseline
line that now resolves or whose page no longer names it, so the list only shrinks. A line with a reason after `#`
names something that is not this repository's code on purpose — a clippy lint, a third-party API or product, a name
a page cites as never built or removed; a line without one is drift, fixed on its page. `--update-baseline`
rewrites the list from today's misses. The suite is `scripts/test-check-identifiers.py`.
"""
from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BASELINE = 'scripts/identifiers-baseline.txt'
SUITE = 'scripts/test-check-identifiers.py'
TOKEN = re.compile(r'[A-Za-z_][A-Za-z0-9_]*')
SNAKE = re.compile(r'[a-z][a-z0-9]*(?:_[a-z0-9]+){2,}')
UPPER = re.compile(r'[A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+')
CAMEL = re.compile(r'[A-Z][a-z0-9]+(?:[A-Z][a-z0-9]+)+')
PATH = re.compile(r'[A-Za-z_][A-Za-z0-9_]*(?:::[A-Za-z_][A-Za-z0-9_]*)+')
CALL = re.compile(r'([A-Za-z_][A-Za-z0-9_]*(?:::[A-Za-z_][A-Za-z0-9_]*)*)\(\)')
CODE_DIRS = ('src/', 'tests/', 'examples/', 'scripts/', '.github/')
SKIP_SEGMENTS = {'Self', 'self', 'super', 'crate'}
STD = {'std', 'core', 'alloc'}


def tracked(root: Path) -> list[str]:
    return subprocess.check_output(['git', 'ls-files', '--cached', '--others', '--exclude-standard'],
                                   cwd=root, text=True).splitlines()


def code_file(path: str) -> bool:
    if path.endswith('.md') or path.startswith(('docs/', 'scripts/test-check-')) or path == BASELINE:
        return False  # the gates' mutation suites plant missing names, so a name found there proves nothing
    if path == 'Makefile' or path.startswith(CODE_DIRS):
        return True
    first = path.split('/')[0]
    return '/' in path and (first.startswith('mycelium') or first.endswith('-mycelium'))


def tokens(root: Path, names: list[str]) -> set[str]:
    out = set()
    for path in names:
        if not code_file(path):
            continue
        file = root / path
        try:
            text = file.read_text()
        except (UnicodeDecodeError, IsADirectoryError, FileNotFoundError):
            continue
        if path.endswith('.rs'):
            text = '\n'.join(line for line in text.splitlines() if not line.lstrip().startswith('//'))
        out.update(TOKEN.findall(text))
    return out


def local_modules(names: list[str]) -> set[str]:
    """The module names this repository's Rust sources declare by file or directory (`src/agent/http/` is `http`)."""
    out = set()
    for path in names:
        if path.endswith('.rs') and '/src/' in f'/{path}':
            parts = path[:-3].split('/')
            src = parts.index('src')
            out.update(x for x in parts[src + 1:] if x not in ('mod', 'lib', 'main'))
    return out


def external_crates(root: Path, names: list[str] | None = None) -> set[str]:
    """The crates a path's first segment may name that are not this repository's: `Cargo.lock`'s packages and
    `std`, less the workspace's crates and any name that is also a local module (`http`), whose paths are checked."""
    lock = root / 'Cargo.lock'
    packages = set(re.findall(r'(?m)^name = "([^"]+)"', lock.read_text())) if lock.exists() else set()
    local = {p.parent.name for p in root.glob('*/Cargo.toml')} | {'mycelium'}
    modules = local_modules(names if names is not None else tracked(root))
    return ({n.replace('-', '_') for n in packages - local} | STD) - modules


DATED_RECORDS = {'docs/wiki/dev/history.md'}  # the delivery ledger: each entry names the code as it stood that day


def pages(root: Path, names: list[str]) -> list[str]:
    return sorted(p for p in names if p.startswith('docs/wiki/') and p.endswith('.md') and '/.log/' not in p
                  and p not in DATED_RECORDS and (root / p).exists())


def spans(text: str) -> list[str]:
    """Inline code spans outside fenced blocks."""
    text = re.sub(r'(?ms)^\s*(```|~~~).*?^\s*\1[^\n]*$', '', text)
    return re.findall(r'(?<!`)`([^`\n]+)`(?!`)', text)


def names_in(span: str, external: set[str]) -> list[str]:
    """The identifiers a code span names, by the shapes in the module doc."""
    s = span.strip()
    if any(c in s for c in ' /=') or s.startswith(('-', '$', '#', '.', '"', "'")):
        if not re.fullmatch(r'[A-Za-z_:][A-Za-z0-9_:]*\(\)', s):
            return []
    s = re.sub(r'<.*?>', '', s)
    found = []
    for m in CALL.finditer(s):
        segs = m.group(1).split('::')
        if segs[0] not in external:
            found += [x for x in segs if x not in SKIP_SEGMENTS]
    for m in PATH.finditer(s):
        segs = m.group(0).split('::')
        if segs[0] in external:
            continue
        found += [x for x in segs if x not in SKIP_SEGMENTS and (SNAKE.fullmatch(x) or UPPER.fullmatch(x)
                                                                  or CAMEL.fullmatch(x) or len(x) > 2)]
    if not found and re.fullmatch(r'[A-Za-z_][A-Za-z0-9_]*', s):
        if SNAKE.fullmatch(s) or UPPER.fullmatch(s) or CAMEL.fullmatch(s):
            found.append(s)
    seen = []
    for x in found:
        if x not in seen:
            seen.append(x)
    return seen


def misses(root: Path) -> list[tuple[str, str]]:
    names = tracked(root)
    known, external = tokens(root, names), external_crates(root, names)
    out = []
    for page in pages(root, names):
        page_names = []
        for span in spans((root / page).read_text()):
            page_names += names_in(span, external)
        for name in sorted(set(page_names)):
            if name not in known:
                out.append((page, name))
    return out


def read_baseline(root: Path) -> set[tuple[str, str]]:
    file = root / BASELINE
    if not file.exists():
        return set()
    out = set()
    for line in file.read_text().splitlines():
        line = line.split('#', 1)[0].strip()
        if line:
            page, _, name = line.partition(' ')
            out.add((page, name.strip()))
    return out


HEADER = ('# Identifiers wiki pages name that are not in the code (scripts/check-identifiers.py). Each line is\n'
          '# `<page> <name>`. A line with a reason after `#` names, on purpose, something that is not this\n'
          '# repository\'s code (a clippy lint, a third-party API or product, a name cited as never built or removed).\n'
          '# A line without one is drift: fix the page and delete the line.\n')


def check(root: Path) -> tuple[list[str], int, int]:
    found = misses(root)
    baseline = read_baseline(root)
    errors = [f'{page}: `{name}` is not in the code (renamed or removed?) — fix the page' for page, name in found
              if (page, name) not in baseline]
    current = set(found)
    errors += [f'{BASELINE}: `{page} {name}` resolves now or is no longer named — delete the line'
               for page, name in sorted(baseline - current)]
    return errors, len(found), len(baseline & current)


if __name__ == '__main__':
    if sys.argv[1:] == ['--update-baseline']:
        found, reasons = misses(ROOT), {}
        if (ROOT / BASELINE).exists():  # keep each surviving line's reason
            for line in (ROOT / BASELINE).read_text().splitlines():
                entry, sep, why = line.partition('#')
                if entry.strip() and sep:
                    reasons[entry.strip()] = f'  # {why.strip()}'
        (ROOT / BASELINE).write_text(HEADER + ''.join(f'{p} {n}{reasons.get(f"{p} {n}", "")}\n' for p, n in found))
        print(f'check-identifiers: baseline rewritten, {len(found)} misses')
        sys.exit(0)
    errors, total, baselined = check(ROOT)
    for error in errors:
        print(error, file=sys.stderr)
    print(f'check-identifiers: {total} misses, {baselined} of them in the baseline, {len(errors)} failures')
    sys.exit(bool(errors))
