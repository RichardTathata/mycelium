#!/usr/bin/env python3
"""Mutation checks: removing a route or introducing drift must fail the gate. --list: its cases."""
import importlib.util
import sys
from pathlib import Path
from unittest.mock import patch

# Verification policy rule 3: each case prints `@@case@@ <suite>::<case>` as it starts; --list names them all.
SUITE = 'scripts/test-check-materials.py'
CASES = ['baseline', 'missing-resource', 'missing-reader-route', 'missing-accessibility', 'stale-claim', 'dated-copy', 'missing-limits-section',
         'philosophy-missing-resource', 'paper-missing-resource', 'skill-missing-resource', 'paper-not-claim-scanned']
if sys.argv[1:] == ['--list']:
    for c in CASES:
        print(f'@@case-list@@ {SUITE}::{c}')
    sys.exit(0)


def case(name):
    assert name in CASES, name
    print(f'@@case@@ {SUITE}::{name}', flush=True)


spec = importlib.util.spec_from_file_location('materials', Path(__file__).with_name('check-materials.py'))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
original = Path.read_text


def mutated(relative, old, new, expected):
    target = module.ROOT / relative
    assert old in original(target), f'fixture no longer matches: {relative}'
    def read(path, *args, **kwargs):
        text = original(path, *args, **kwargs)
        return text.replace(old, new) if path == target else text
    with patch.object(Path, 'read_text', read):
        errors, _, _ = module.check(module.ROOT)
    assert any(expected in error for error in errors), errors


case('baseline')
assert module.check(module.ROOT)[0] == []
case('missing-resource')
mutated('docs/README.md', '(capabilities.md)', '(removed.md)', 'missing resource removed.md')
case('missing-reader-route')
mutated('docs/capabilities.md', '(guide/21-mandates.md)', '(guide/20-authorising-actions.md)', 'missing reader route guide/21-mandates.md')
case('missing-accessibility')
mutated('docs/publications/customer-pitch.html', 'aria-label="Next slide"', 'title="Next slide"', 'missing accessibility support')
case('stale-claim')
mutated('README.md', '# Mycelium', '# Mycelium\n\nEvery action runs under explicit authority and leaves a record you can replay.', 'stale claim')
case('dated-copy')
# A deck that restates what-is-proven.md under a date, in any wording or wrapped across source lines.
mutated('docs/publications/presentation.html', '<div class="slide-title">Proven, demonstrated',
        'This slide summarises the page as\n      of 2026-12-21 (v2.44.0).<div class="slide-title">Proven, demonstrated', 'dated copy')
mutated('docs/publications/customer-pitch.html', "honest about the rest.</em></div>",
        "honest about the rest.</em></div>Summary As Of 2026-12-21.", 'dated copy')
case('missing-limits-section')
mutated('mycelium-py/README.md', '## What this does not establish', '## Limits', 'missing the limits section')
case('philosophy-missing-resource')
mutated('docs/philosophy.md', '# Mycelium — Architectural Philosophy', '# Mycelium — Architectural Philosophy\n\n[gone](planted-gone.md)', 'docs/philosophy.md: missing resource planted-gone.md')
case('paper-missing-resource')
mutated('docs/publications/paper1/paper.md', '# The Coordinator Trap', '[gone](planted-gone.md)\n\n# The Coordinator Trap', 'paper1/paper.md: missing resource planted-gone.md')
case('skill-missing-resource')
mutated('.claude/commands/wiki-lint.md', '](../../docs/wiki/dev/concurrency/lock-free-and-atomics.md)', '](../../docs/wiki/dev/concurrency/planted-gone.md)', 'wiki-lint.md: missing resource ../../docs/wiki/dev/concurrency/planted-gone.md')
case('paper-not-claim-scanned')  # a paper is a dated record: its wording is not held to today's claims
target = module.ROOT / 'docs/publications/paper1/paper.md'
def read(path, *args, **kwargs):
    text = original(path, *args, **kwargs)
    return text + '\n' + module.STALE[0] if path == target else text
with patch.object(Path, 'read_text', read):
    assert module.check(module.ROOT)[0] == [], module.check(module.ROOT)[0]
print(f'test-check-materials: {len(CASES) - 2} negative mutations rejected; the baseline and an unscanned claim passed')
