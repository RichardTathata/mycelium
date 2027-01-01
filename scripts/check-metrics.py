#!/usr/bin/env python3
"""docs/operations/metrics.md names every metric that the code emits, and no other.

A metric is a `counter!`, `gauge!` or `histogram!` with a literal name in a crate's own sources (tests, examples and
fuzz targets are left out), or, where the name is a variable, every metric name written as a literal in that file. On
the page, a metric is a name in code form in the first cell of a table row whose header is `Metric`. A gauge's or
histogram's row says so, since nothing in its name does. Run by `make check` and CI; its mutation suite is
scripts/test-check-metrics.py."""
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PAGE = 'docs/operations/metrics.md'
MACRO = re.compile(r'\b(counter|gauge|histogram)!\(\s*(?:"([^"]+)"|([A-Za-z_]\w*))')
NAME = re.compile(r'"((?:gossip|gateway|mycelium)_[a-z0-9_]+_total)"')
CELL = re.compile(r'`((?:gossip|gateway|mycelium)_[a-z0-9_]+)`')
SKIP = re.compile(r'(^|/)(tests|examples|benches|fuzz)/|tests?\.rs$')


def sources(root):
    """The tracked Rust files that ship, or every one below `root` where it is no repository (the mutation suite)."""
    if (root / '.git').exists():
        listed = subprocess.run(['git', 'ls-files', '*.rs'], cwd=root, capture_output=True, text=True, check=True).stdout.split('\n')
    else:
        listed = [p.relative_to(root).as_posix() for p in root.rglob('*.rs')]
    return [f for f in listed if f and not SKIP.search(f) and (root / f).exists()]


def emitted(root):
    """{name: (kind, file)}"""
    out = {}
    for rel in sources(root):
        text = (root / rel).read_text()
        for m in MACRO.finditer(text):
            if m.group(2):
                out.setdefault(m.group(2), (m.group(1), rel))
            else:
                for name in NAME.findall(text):
                    out.setdefault(name, (m.group(1), rel))
    return out


def documented(root):
    """{name: the row's second cell}"""
    out, inside = {}, False
    for line in (root / PAGE).read_text().splitlines():
        if not line.startswith('|'):
            inside = False
            continue
        cells = [c.strip() for c in line.strip('|').split('|')]
        if cells[0] == 'Metric':
            inside = True
        elif inside:
            for name in CELL.findall(cells[0]):
                out[name] = cells[1]
    return out


def check(root):
    code, page = emitted(root), documented(root)
    errors = []
    if not code:
        errors.append('no metric found in the code (the parser or the code changed)')
    for name in sorted(code.keys() - page.keys()):
        errors.append(f'{PAGE}: `{name}` ({code[name][0]}, {code[name][1]}) has no row')
    for name in sorted(page.keys() - code.keys()):
        errors.append(f'{PAGE}: `{name}` has a row, and no code emits it')
    for name in sorted(code.keys() & page.keys()):
        kind = code[name][0]
        says = next((k for k in ('gauge', 'histogram') if page[name].lower().startswith(k)), 'counter')
        if kind != says:
            errors.append(f'{PAGE}: `{name}` is a {kind}, and its row says {says}')
    return errors


if __name__ == '__main__':
    found = check(ROOT)
    for e in found:
        print(f'check-metrics: {e}', file=sys.stderr)
    print(f'check-metrics: {len(emitted(ROOT))} metrics, {len(found)} problem(s)')
    sys.exit(bool(found))
