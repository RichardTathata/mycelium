#!/usr/bin/env python3
"""The list of what the library can do, docs/examples/capabilities.toml, is complete, and each item says which example shows it.

Nothing a reader can reach may be on no row. Each of these must be on a row, or under [exclusion] with a reason:
  * every feature of docs/features/registry.toml (which maps every guarantee, rule, glossary term, unit-file key, Cargo
    feature and crate to a feature);
  * every surface that has no id there: the subcommands and the programs of the release (`cli:`, `bin:`), the gateway's
    routes (`route:`), and the methods of the two SDKs' agent (`py:`, `ts:`). A surface is on exactly one row; a row may
    name several with a trailing `*`, and a name that matches nothing fails.
An example is a name of the matrix in examples/README.md, or one of [planned], which leaves that list when it exists.

    check-capabilities.py            check; say how many capabilities an example shows
    check-capabilities.py --write    write the page made from the list, docs/reference/capabilities.md
    check-capabilities.py --final    for the 3.0 cut: nothing planned, and every capability on an example's page
    (--root DIR: the tests use it)
"""
import importlib.util
import re
import sys
import tomllib
from pathlib import Path

LIST = 'docs/examples/capabilities.toml'
PAGE = 'docs/reference/capabilities.md'
KEYS = {'chapter', 'name', 'features', 'surfaces', 'examples', 'without_example'}
CHAPTERS = ['A fleet that grows', 'Share state', 'Signal', 'Agree', 'Grow capabilities', 'Govern authority', 'Secure',
            'Operate', 'Audit and prove', 'Extend']


def module(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), Path(__file__).with_name(f'{name}.py'))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def methods(text, cls, pattern):
    """The public methods of one class: `pattern` finds them in the text from its declaration to the next class."""
    start = re.search(cls, text, re.M)
    if not start:
        return set()
    rest = text[start.end():]
    end = re.search(r'^(?:export )?class ', rest, re.M)
    return {m for m in re.findall(pattern, rest[:end.start()] if end else rest, re.M) if m not in ('constructor', 'close', 'aclose')}


def routes(root):
    """Every path a shipped router declares. The gateway's own router is mounted at /gateway (src/agent/http/mod.rs)."""
    out = set()
    files = [root / 'src/agent/http', *root.glob('mycelium-*/src')]
    for f in sorted(p for d in files for p in d.rglob('*.rs')):
        if 'test' in f.name:
            continue
        text = f.read_text(encoding='utf-8').split('#[cfg(test)]\nmod ')[0]
        text = re.sub(r'^\s*//.*$', '', text, flags=re.M)
        for verb, path in re.findall(r'\.(route|public|gated|admitted)\(\s*"(/[^"]*)"', text):
            nested = verb == 'route' and f.name == 'mod.rs' and f.parent.name == 'http'
            out.add(f'/gateway{path}' if nested else path)
        out.update(re.findall(r'^\s*\("(/[^"]+)",\s*RoutePolicy::', text, re.M))
    return out


def surfaces(root):
    """{id}: what a reader can reach that the feature registry has no id for."""
    main = (root / 'src/main.rs').read_text(encoding='utf-8')
    main = main[main.index('fn main('):main.index('parse_args()?')]  # the subcommands, and not their own verbs
    out = {f'cli:{v}' for v in re.findall(r'Some\("([a-z][a-z-]*)"\)', main)}
    for manifest in [root / 'Cargo.toml', *sorted(root.glob('mycelium-*/Cargo.toml'))]:
        data = tomllib.loads(manifest.read_text(encoding='utf-8'))
        out.update(f'bin:{b["name"]}' for b in data.get('bin', []))
    out.update(f'route:{r}' for r in routes(root))
    py = root / 'mycelium-py/src/mycelium/agent.py'
    ts = root / 'mycelium-ts/src/agent.ts'
    out.update(f'py:{m}' for m in methods(py.read_text(encoding='utf-8'), r'^class MyceliumAgent\b', r'^    (?:async )?def ([a-z]\w*)'))
    out.update(f'ts:{m}' for m in methods(ts.read_text(encoding='utf-8'), r'^export class MyceliumAgent\b', r'^  (?:async |get )?([a-z]\w*)(?:<[^>\n]*>)?\('))
    return out


def matches(name, found):
    return {s for s in found if s.startswith(name[:-1])} if name.endswith('*') else {name} & found


def example_pages(root):
    """{program: its page} from the pages' front matter."""
    front = module('check-example-pages').front_matter
    out = {}
    for p in sorted((root / 'docs/examples').glob('*.md')):
        fm = front(p.read_text(encoding='utf-8'))
        for src in [fm.get('source'), *fm.get('members', [])]:
            if src:
                out[Path(src).stem] = p.name
    return out


def check(root, final=False):
    data = tomllib.loads((root / LIST).read_text(encoding='utf-8'))
    rows, planned, exclusions = data.get('capability', {}), data.get('planned', {}), data.get('exclusion', {})
    matrix = module('check-feature-pages').example_rows(root)
    registry = tomllib.loads((root / 'docs/features/registry.toml').read_text(encoding='utf-8'))
    features = {f['page'][:-3] for f in registry['feature']}
    found, problems, owner = surfaces(root), [], {}
    pages = example_pages(root)
    for s, reason in exclusions.items():
        if not matches(s, found):
            problems.append(f'[exclusion] {s} matches nothing')
        if not isinstance(reason, str) or len(reason) < 12:
            problems.append(f'[exclusion] {s} has no reason')
        for m in matches(s, found):
            owner[m] = '[exclusion]'
    used, shown = set(), set()
    for cid, row in rows.items():
        def fail(m):
            problems.append(f'{cid}: {m}')
        if not re.fullmatch(r'[A-Z]{2}\d+', cid):
            fail('an id is two capitals and a number')
        for k in set(row) - KEYS:
            fail(f'unknown key {k}')
        if row.get('chapter') not in range(1, 11):
            fail('chapter is not 1 to 10')
        if not row.get('name'):
            fail('has no name')
        for f in row.get('features', []):
            if f not in features:
                fail(f'feature {f} is not in docs/features/registry.toml')
            used.add(f)
        for s in row.get('surfaces', []):
            hit = matches(s, found)
            if not hit:
                fail(f'{s} matches nothing')
            for m in hit:
                if m in owner:
                    fail(f'{m} is on {owner[m]} too')
                owner[m] = cid
        examples = row.get('examples', [])
        if bool(examples) == bool(row.get('without_example')):
            fail('names an example, or says why there is none (without_example), and not both')
        for e in examples:
            if e not in matrix and e not in planned:
                fail(f'example {e} is neither in examples/README.md nor in [planned]')
        if any(e in pages for e in examples):
            shown.add(cid)
        elif final and examples:
            fail('no example page shows it')
    for f in sorted(features - used):
        problems.append(f'feature {f} is on no row')
    for s in sorted(found - owner.keys()):
        problems.append(f'{s} is on no row, and has no [exclusion]')
    for e in planned:
        if e in matrix:
            problems.append(f'[planned] {e} exists: take it out')
        if not any(e in r.get('examples', []) for r in rows.values()):
            problems.append(f'[planned] {e} shows nothing')
        if final:
            problems.append(f'[planned] {e} is not written')
    text = render(rows, matrix, pages, {f['page'][:-3]: f['name'] for f in registry['feature']})
    path = root / PAGE
    if not path.is_file() or path.read_text(encoding='utf-8') != text:
        problems.append(f'{PAGE} is not what {LIST} gives: run python3 scripts/check-capabilities.py --write')
    now = {c for c, r in rows.items() if any(e in matrix for e in r.get('examples', []))}
    return problems, text, (len(rows), len(now), len(shown), len(found))


def render(rows, matrix, pages, names):
    out = ['# What the library can do', '', '<!-- Made from docs/examples/capabilities.toml by scripts/check-capabilities.py --write. Edit that file. -->', '',
           'Every capability, by the chapter of [the journey](../journey/README.md) it belongs to. A dash means that no',
           'example shows it on its own.', '']
    for n, title in enumerate(CHAPTERS, 1):
        out += [f'## {n}. {title}', '', '| Capability | Feature page | Example |', '|---|---|---|']
        for cid, r in rows.items():
            if r.get('chapter') != n:
                continue
            feats = ', '.join(f'[{names.get(f, f)}](../features/{f}.md)' for f in r.get('features', [])) or '—'
            shown = [f'[`{e}`](../examples/{pages[e]})' if e in pages else f'[`{e}`](../../examples/README.md#the-capability-matrix)'
                     for e in r.get('examples', []) if e in pages or e in matrix]
            out.append(f'| <a id="{cid.lower()}"></a>{r.get("name", "")} | {feats} | {", ".join(shown) or "—"} |')
        out.append('')
    return '\n'.join(out).rstrip('\n') + '\n'


def main(argv):
    root = Path(argv[argv.index('--root') + 1]) if '--root' in argv else Path(__file__).resolve().parents[1]
    problems, text, (n, now, shown, found) = check(root, '--final' in argv)
    if '--write' in argv:
        (root / PAGE).write_text(text, encoding='utf-8')
        problems = [p for p in problems if '--write' not in p]
    for p in problems:
        print(p)
    print(f'check-capabilities: {n} capabilities over {found} surfaces; an example shows {now}, {shown} on a page of its own; '
          f'{len(problems)} problem(s)')
    return bool(problems)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
