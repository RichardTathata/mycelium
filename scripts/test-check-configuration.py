#!/usr/bin/env python3
"""Mutation checks for scripts/check-configuration.py: each planted difference between the code and the page must be
named, and the repository as it stands must pass. --list: its cases."""
import importlib.util
import sys
import tempfile
from pathlib import Path

SUITE = 'scripts/test-check-configuration.py'
spec = importlib.util.spec_from_file_location('check_configuration', Path(__file__).resolve().with_name('check-configuration.py'))
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)

CODE = '''pub struct GossipConfig {
    /// The port.
    pub bind_port: u16,
    pub order: bool,
}
impl GossipConfig {
    pub const ENV_OVERRIDES: &'static [&'static str] = &["GOSSIP_BIND_PORT"];
}
'''
PAGE = '''## The fields

| field | default | variable | what it does |
|---|---|---|---|
| bind_port | `8080` | `GOSSIP_BIND_PORT` | a port |
| order | `false` | | an order |

## The tables in the file

| elsewhere | no field |
'''


def run(code=CODE, page=PAGE):
    with tempfile.TemporaryDirectory() as d:
        for rel, text in ((gate.CODE, code), (gate.PAGE, page)):
            (Path(d) / rel).parent.mkdir(parents=True, exist_ok=True)
            (Path(d) / rel).write_text(text)
        return gate.check(Path(d))


def names(errors, text):
    return any(text in e for e in errors)


CASES = {
    'planted-tree-passes': lambda: run() == [],
    'repository-passes': lambda: gate.check(gate.ROOT) == [],
    'field-without-a-row': lambda: names(run(code=CODE.replace('pub order', 'pub new_field: u8,\n    pub order')), '`new_field` has no row'),
    'row-without-a-field': lambda: names(run(code=CODE.replace('    pub order: bool,\n', '')), '`order` is no field'),
    'two-rows': lambda: names(run(page=PAGE.replace('\n## The tables', '| order | | | again |\n\n## The tables')), 'more than one row') or
                        names(run(page=PAGE.replace('| order | `false`', '| order | | | again |\n| order | `false`')), 'more than one row'),
    'variable-without-a-row': lambda: names(run(page=PAGE.replace('`GOSSIP_BIND_PORT`', '')), '`GOSSIP_BIND_PORT` is on no row'),
    'variable-nobody-reads': lambda: names(run(page=PAGE.replace('| `false` | |', '| `false` | `GOSSIP_ORDER` |')), '`GOSSIP_ORDER` is read by nothing'),
    'parser-guard': lambda: names(run(code='pub struct Other {\n}\n'), 'the parser or the code changed'),
}

if '--list' in sys.argv:
    for name in CASES:
        print(f'@@case-list@@ {SUITE}::{name}')
    sys.exit(0)
failed = 0
for name, case in CASES.items():
    print(f'@@case@@ {SUITE}::{name}', flush=True)
    if not case():
        failed += 1
        print(f'FAILED: {name}', file=sys.stderr)
print(f'test-check-configuration: {len(CASES)} cases, {failed} failed')
sys.exit(bool(failed))
