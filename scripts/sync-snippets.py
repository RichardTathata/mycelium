#!/usr/bin/env python3
"""Code on a page is a copy of a marked region of a file CI runs, and the copy cannot drift.

In the source:      // ANCHOR: award        … the lines …        // ANCHOR_END: award      (`#` in Python, TOML, shell)
On the page, right before the fence:        <!-- snippet: mycelium-commitment/examples/redistribution_cn.rs#award -->

    python3 scripts/sync-snippets.py --check [--root DIR]     fail on a fence that differs from its region, a region
                                                              that does not exist, one no page quotes, and a source
                                                              that CI does not run
    python3 scripts/sync-snippets.py --write                  refresh the fences

The code is in the Markdown, so GitHub shows it. The region loses its common indentation and any marker inside it.
A source may be quoted when it is an example whose *CI* cell in examples/README.md is ✓ or ✓ᵖ (the cell is tied to the
workflows by scripts/check-example-matrix.py), a file under such a row's
directory or under the folder of a ✓ *Declared* cell (scripts/wire-check-examples.sh checks each), or one under a `tests/`
directory or `templates/` (CI writes and runs each template). `#all` is the whole file. That CI runs that one file is not checked for a file found by its directory: the page says
which job uses it. No third-party packages.
"""
import re
import subprocess
import sys
import textwrap
from pathlib import Path

MARK = re.compile(r'^\s*(?://|#)\s*ANCHOR(_END)?:\s*([\w-]+)\s*$')
TAG = re.compile(r'^<!-- snippet: (\S+?)#([\w-]+) -->$')
FENCE = re.compile(r'^(`{3,})(.*)$')


def regions(text):
    """{name: code} of a source file; ValueError on a marker that is not closed, opened twice or never opened."""
    lines, start, out = text.splitlines(), {}, {}
    for i, line in enumerate(lines):
        if not (m := MARK.match(line)):
            continue
        end, name = m[1], m[2]
        if not end:
            if name in start or name in out:
                raise ValueError(f'ANCHOR {name} is opened twice')
            start[name] = i + 1
        elif name not in start:
            raise ValueError(f'ANCHOR_END {name} has no ANCHOR')
        else:
            body = [l for l in lines[start.pop(name):i] if not MARK.match(l)]
            out[name] = textwrap.dedent('\n'.join(body)).strip('\n')
    if start:
        raise ValueError(f'ANCHOR {sorted(start)[0]} has no ANCHOR_END')
    out.setdefault('all', '\n'.join(l for l in lines if not MARK.match(l)).strip('\n'))
    return out


def run_in_ci(root):
    """The example sources whose matrix row says CI runs them, and the declaration folders it says are checked."""
    out = set()
    for line in (root / 'examples/README.md').read_text(encoding='utf-8').splitlines():
        m = re.search(r'\[src\]\(([^)]+)\)', line)
        cells = [c.strip() for c in line.strip().strip('|').split('|')]
        if m and len(cells) == 12 and cells[10] in ('✓', '✓ᵖ'):
            out.add((root / 'examples' / m[1]).resolve().relative_to(root.resolve()).as_posix())
        if m and len(cells) == 12 and (d := re.fullmatch(r'\[✓\]\((units/[\w-]+)/?\)', cells[11])):
            out.add('examples/' + d[1])
    return out


def sync(root, pages):
    """(problems, {page: its text with every fence refreshed}, the regions quoted)"""
    problems, new, quoted, cache, ran = [], {}, set(), {}, run_in_ci(root)
    for page in pages:
        lines, out, i = (root / page).read_text(encoding='utf-8').split('\n'), [], 0
        while i < len(lines):
            out.append(lines[i])
            m = TAG.match(lines[i].strip())
            i += 1
            if not m:
                continue
            src, name = m[1], m[2]
            where = f'{page}: {src}#{name}'
            if src not in cache:
                try:
                    cache[src] = regions((root / src).read_text(encoding='utf-8'))
                except (OSError, ValueError) as e:
                    problems.append(f'{page}: {src}: {e}')
                    cache[src] = {}
            if not any(src == r or src.startswith(f'{r}/') for r in ran) and '/tests/' not in f'/{src}' and not src.startswith('templates/'):
                problems.append(f'{where}: CI does not run this file (examples/README.md, the CI column)')
            quoted.add((src, name))
            code = cache[src].get(name)
            fence = FENCE.match(lines[i]) if i < len(lines) else None
            if code is None or not fence:
                problems.append(f'{where}: ' + ('no such region' if code is None else 'no fence follows the snippet line'))
                continue
            end = next((k for k in range(i + 1, len(lines)) if lines[k].strip() == fence[1]), None)
            if end is None:
                problems.append(f'{where}: the fence is not closed')
                continue
            if '\n'.join(lines[i + 1:end]) != code:
                problems.append(f'{where}: the page differs from the source: run python3 scripts/sync-snippets.py --write')
            out += [lines[i], *code.split('\n'), lines[end]]
            i = end + 1
        new[page] = '\n'.join(out)
    for src in sorted({s for s, _ in quoted}):
        for name in sorted(set(cache[src]) - {'all'} - {n for s, n in quoted if s == src}):
            problems.append(f'{src}#{name}: no page quotes this region')
    return problems, new, quoted


def main(argv):
    root = Path(argv[argv.index('--root') + 1]) if '--root' in argv else Path(__file__).resolve().parents[1]
    if not ({'--check', '--write'} & set(argv)):
        print(__doc__)
        return 2
    names = subprocess.run(['git', 'ls-files', '--cached', '--others', '--exclude-standard', '*.md'], cwd=root,
                           capture_output=True, text=True).stdout.splitlines() or [p.relative_to(root).as_posix() for p in root.rglob('*.md')]
    pages = [p for p in names if (root / p).is_file() and '\n<!-- snippet: ' in (root / p).read_text(encoding='utf-8')]
    problems, new, quoted = sync(root, pages)
    if '--write' in argv:
        for page, text in new.items():
            if (root / page).read_text(encoding='utf-8') != text:
                (root / page).write_text(text, encoding='utf-8')
                print(f'wrote {page}')
        problems = [p for p in problems if '--write' not in p]
    for p in problems:
        print(p)
    print(f'sync-snippets: {len(quoted)} region(s) on {len(pages)} page(s), {len(problems)} problem(s)')
    return bool(problems)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
