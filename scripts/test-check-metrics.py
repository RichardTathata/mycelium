#!/usr/bin/env python3
"""Mutation checks for scripts/check-metrics.py: each planted difference between the code and the page must be named, and
the repository as it stands must pass. --list: its cases."""
import importlib.util
import sys
import tempfile
from pathlib import Path

SUITE = 'scripts/test-check-metrics.py'
spec = importlib.util.spec_from_file_location('check_metrics', Path(__file__).resolve().with_name('check-metrics.py'))
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)

CODE = '''fn a() { metrics::counter!("gossip_a_total", "door" => d).increment(1); }
fn b() { metrics::gauge!(
    "gossip_b").set(1.0); }
fn c() { metrics::histogram!("gossip_c_ms").record(1.0); }
'''
DYNAMIC = '''const N: &str = "mycelium_d_total";
fn note(metric: &'static str) { metrics::counter!(metric).increment(1); }
'''
PAGE = '''# Metrics

| Metric | What it says | What to do |
|---|---|---|
| `gossip_a_total`, `mycelium_d_total` | counts | |
| `gossip_b` | Gauge. Now | `gossip_elsewhere_total` is not a row |
| `gossip_c_ms` | Histogram. Time | |

| In `/stats` | As a metric |
|---|---|
| `gossip_stats_total` | another table |
'''


def run(code=CODE, dynamic=DYNAMIC, page=PAGE, extra=()):
    with tempfile.TemporaryDirectory() as d:
        root = Path(d)
        for rel, text in [('src/a.rs', code), ('crate/src/d.rs', dynamic), (gate.PAGE, page), *extra]:
            (root / rel).parent.mkdir(parents=True, exist_ok=True)
            (root / rel).write_text(text)
        return gate.check(root)


CASES = {
    'planted-tree-passes': lambda: run() == [],
    'repository-passes': lambda: gate.check(gate.ROOT) == [],
    'missing-row': lambda: any('gossip_a_total` (counter, src/a.rs) has no row' in e for e in run(page=PAGE.replace('`gossip_a_total`, ', ''))),
    'missing-row-of-a-dynamic-name': lambda: any('mycelium_d_total' in e for e in run(page=PAGE.replace(', `mycelium_d_total`', ''))),
    'row-without-code': lambda: any('`gossip_b` has a row, and no code' in e for e in run(code=CODE.replace('gossip_b', 'gossip_z'))),
    'gauge-not-said': lambda: any('is a gauge' in e for e in run(page=PAGE.replace('Gauge. ', ''))),
    'histogram-not-said': lambda: any('is a histogram' in e for e in run(page=PAGE.replace('Histogram. ', ''))),
    'counter-called-gauge': lambda: any('is a counter' in e for e in run(page=PAGE.replace('| counts |', '| Gauge. Now |'))),
    'name-in-another-table-is-no-row': lambda: any('gossip_s_total' in e for e in run(
        code=CODE + 'fn s() { metrics::counter!("gossip_s_total"); }', page=PAGE.replace('gossip_stats_total', 'gossip_s_total'))),
    'test-sources-do-not-count': lambda: run(extra=[('tests/t.rs', CODE.replace('gossip_a', 'gossip_t')), ('src/x_tests.rs', CODE.replace('gossip_a', 'gossip_t'))]) == [],
    'no-metric-at-all': lambda: any('no metric found' in e for e in run(code='', dynamic='')),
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
print(f'test-check-metrics: {len(CASES)} cases, {failed} failed')
sys.exit(bool(failed))
