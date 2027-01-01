#!/usr/bin/env python3
"""Every reader page has one row in docs/coverage-map.toml that says where it goes and whether it is refreshed.

Which files are reader pages is decided in scripts/check-no-history.py (kind()), in one place for both. The check fails:
  * when a tracked .md or .html file is neither a reader page nor excluded there or in OUTSIDE below, with a reason;
  * when a reader page has no row, or a row names a file that does not exist while its fate says it stays;
  * when a row has an unknown state or fate, or its fate needs destinations and it names none, or a destination is
    neither a file nor a page in [planned]; and when a [planned] page exists, or nothing goes there;
  * when a row is `refreshed` and its page has history on it (the whole file, not only new lines), or a line in
    scripts/example-pages-baseline.txt; or its fate is to go and the file is still there, or a destination is not;
  * when a page that stays is not in mkdocs.yml's nav, and its row does not say why (`off_site`);
  * with --base REF, when a file with a row at REF is gone and its row with it, or a row that was `refreshed` at REF is
    `old` now and does not say why (`reopened`).

    check-coverage-map.py [--root DIR] [--base REF] [--summary] [--final]
--summary counts the rows by fate and state. --final, for the 3.0 cut, also fails on any row that is `old`.
"""
import importlib.util
import subprocess
import sys
import tomllib
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
MAP = 'docs/coverage-map.toml'
STATES = ('old', 'refreshed')
STAYS = ('kept', 'new')                            # the file stays at its path
GOES = ('replaced', 'merged', 'split', 'deleted')  # its content goes `into` other pages, and the file is deleted
KEYS = {'state', 'fate', 'into', 'off_site', 'reopened'}
OUTSIDE = {  # tracked .md and .html files that are no reader page and that check-no-history.py does not name
    'CLA.md': 'a legal text', 'CODE_OF_CONDUCT.md': 'a community text',
    '.github/': 'what a pull request starts from', 'tests/': 'notes beside test fixtures',
    'examples/community/sample-output/': 'what an example writes',
    'examples/eve_weather/agent/': 'an agent\'s prompt, read by the example',
    'templates/governed-call/skills/': 'a skill file, read by the scaffold',
    'mycelium-wiki/examples/corpus/': 'a corpus, read by the example',
    'docs/overrides/': 'the site theme\'s own parts',
    'docs/features/_template.md': 'what an author copies to start a feature page',
}


def module(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), HERE / f'{name}.py')
    m = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = m
    spec.loader.exec_module(m)
    return m


def named(path, names):
    return any(path == n or (n.endswith('/') and path.startswith(n)) for n in names)


def check(root, final=False, base_ref=None):
    lint, site, pages_gate = module('check-no-history'), module('build-docs-site'), module('check-example-pages')
    problems = []
    try:
        data = tomllib.loads((root / MAP).read_text(encoding='utf-8'))
    except (OSError, tomllib.TOMLDecodeError) as e:
        return [f'{MAP}: {e}'], {}
    rows, planned, crates = data.get('page', {}), data.get('planned', {}), data.get('rustdoc', {})
    files = [f for f in subprocess.run(['git', 'ls-files', '--cached', '--others', '--exclude-standard'], cwd=root,
                                       capture_output=True, text=True).stdout.splitlines() if (root / f).is_file()]
    nav = set(site.nav_pages((root / 'mkdocs.yml').read_text(encoding='utf-8')))
    base = root / pages_gate.BASELINE
    known = {l.split(': ', 1)[0] for l in pages_gate.listed(base.read_text(encoding='utf-8'))} if base.exists() else set()
    excluded = [*lint.EXEMPT, *lint.EXEMPT_PREFIXES, *(f'{d}/' for d in lint.EXEMPT_DIRS)]
    for f in files:
        if not f.endswith(('.md', '.html')):
            continue
        if lint.kind(f) and not named(f, OUTSIDE):
            if f not in rows:
                problems.append(f'{f}: a reader page with no row in {MAP}')
        elif f in rows:
            problems.append(f'{f}: has a row, and is excluded as no reader page')
        elif not (named(f, OUTSIDE) or named(f, excluded) or f.endswith('/CHANGELOG.md')):
            problems.append(f'{f}: neither a reader page nor excluded with a reason (scripts/check-no-history.py, or OUTSIDE here)')
    for n in OUTSIDE:
        if not any(named(f, [n]) for f in files):
            problems.append(f'OUTSIDE names {n}, which does not exist')
    targets = set()
    for path, row in rows.items():
        def fail(m):
            problems.append(f'{path}: {m}')
        state, fate, into = row.get('state'), row.get('fate'), row.get('into', [])
        for k in set(row) - KEYS:
            fail(f'unknown key {k}')
        if state not in STATES:
            fail(f'state {state!r} is not one of {", ".join(STATES)}')
        if fate not in STAYS + GOES:
            fail(f'fate {fate!r} is not one of {", ".join(STAYS + GOES)}')
            continue
        if fate in GOES and not into:
            fail(f'fate {fate} names no destination (`into`)')
        if fate in STAYS and into:
            fail(f'fate {fate} has destinations; say where the content goes, or that it stays')
        targets.update(into)
        here = (root / path).is_file()
        for t in into:
            if not (root / t).is_file() and (t not in planned or state == 'refreshed'):
                fail(f'goes into {t}, which {"does not exist" if t in planned else "is neither a file nor in [planned]"}')
        if not here and (fate in STAYS or state == 'old'):
            fail('does not exist')
        if here and fate in GOES and state == 'refreshed':
            fail(f'is {fate}, and the file is still there')
        if here and state == 'refreshed':
            found, _ = lint.scan(path, (root / path).read_text(encoding='utf-8'))
            for line, entries in sorted(found.items()):
                for rule, text in entries:
                    if rule in lint.STRICT:
                        fail(f'is refreshed, and has history at line {line}: [{rule}] {text!r}')
            if path in known:
                fail(f'is refreshed, and has a line in {pages_gate.BASELINE}')
        if here and path.endswith('.md') and path not in nav and not row.get('off_site'):
            fail('is not in mkdocs.yml\'s nav, and its row does not say why (off_site)')
        for k in ('off_site', 'reopened'):
            if k in row and (not isinstance(row[k], str) or len(row[k]) < 12):
                fail(f'{k} gives no reason')
        if path in nav and row.get('off_site'):
            fail('says off_site, and is in the nav')
        if final and state == 'old':
            fail('is not refreshed')
    for p in planned:
        if (root / p).is_file():
            problems.append(f'[planned] {p} exists: take it out, and give it a row')
        if p not in targets:
            problems.append(f'[planned] {p}: no row goes there')
    for name, state in crates.items():
        if not (root / ('' if name == 'mycelium' else name) / 'Cargo.toml').is_file():
            problems.append(f'[rustdoc] {name} is no crate')
        if state not in STATES:
            problems.append(f'[rustdoc] {name}: state {state!r} is not one of {", ".join(STATES)}')
        if final and state == 'old':
            problems.append(f'[rustdoc] {name}: is not refreshed')
    for f in files:
        d = f.split('/')[0]
        if f == f'{d}/Cargo.toml' and d.startswith('mycelium-') and d not in crates and d not in lint.EXEMPT_DIRS:
            problems.append(f'[rustdoc] has no row for the crate {d}')
    if base_ref:
        r = subprocess.run(['git', 'show', f'{base_ref}:{MAP}'], cwd=root, capture_output=True, text=True)
        if r.returncode == 0:  # the change that adds the map has nothing to compare with
            for p, was in tomllib.loads(r.stdout).get('page', {}).items():
                if was.get('state') == 'refreshed' and rows.get(p, {}).get('state') == 'old' and not rows[p].get('reopened'):
                    problems.append(f'{p}: was refreshed at {base_ref} and is old now: say why (reopened)')
                if p not in rows:
                    problems.append(f'{p}: had a row at {base_ref}, and has none now: a page that goes keeps its row')
    return problems, rows


def main(argv):
    def value(flag):
        return argv[argv.index(flag) + 1] if flag in argv else None
    root = Path(value('--root')).resolve() if '--root' in argv else HERE.parent
    problems, rows = check(root, '--final' in argv, value('--base'))
    for p in sorted(problems):
        print(p)
    if '--summary' in argv:
        for (fate, state), n in sorted(Counter((r.get('fate'), r.get('state')) for r in rows.values()).items()):
            print(f'  {fate:9} {state:9} {n}')
    done = sum(r.get('state') == 'refreshed' for r in rows.values())
    print(f'check-coverage-map: {len(rows)} reader pages, {done} refreshed, {len(rows) - done} old, {len(problems)} problem(s)')
    return bool(problems)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
