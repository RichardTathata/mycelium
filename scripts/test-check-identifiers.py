#!/usr/bin/env python3
"""Mutation checks: a wiki page naming a code item that is not in the code must fail the identifiers gate, a stale
baseline line must fail it, and the unmutated repository must pass it. --list: its cases."""
import importlib.util
import sys
from pathlib import Path
from unittest.mock import patch

# Verification policy rule 3: each case prints `@@case@@ <suite>::<case>` as it starts; --list names them all.
SUITE = 'scripts/test-check-identifiers.py'
CASES = ['baseline', 'present-names-resolve',
         # a page names something the code does not have
         'renamed-test', 'renamed-constant', 'renamed-type', 'renamed-path-member', 'renamed-call',
         'new-page', 'local-module-named-like-a-crate',
         # the baseline only shrinks
         'stale-baseline-line', 'baseline-reason-kept',
         # text the gate must not read as a code item (each a positive baseline)
         'external-crate-path', 'fenced-block', 'log-page', 'history-page', 'prose-and-paths', 'name-only-in-a-comment']
if sys.argv[1:] == ['--list']:
    for c in CASES:
        print(f'@@case-list@@ {SUITE}::{c}')
    sys.exit(0)


def case(name):
    assert name in CASES, name
    print(f'@@case@@ {SUITE}::{name}', flush=True)


spec = importlib.util.spec_from_file_location('identifiers', Path(__file__).with_name('check-identifiers.py'))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
original = Path.read_text
PAGE = 'docs/wiki/dev/concurrency/lock-order.md'
ANCHOR = '# Lock-order table\n'


def run(edits=None, extra=None):
    """The gate's errors with `edits` ({path: [(old, new)]}) applied and `extra` files ({path: text}) added."""
    edits, extra = edits or {}, extra or {}
    for path, pairs in edits.items():
        for old, _ in pairs:
            assert original(module.ROOT / path).count(old) == 1, f'fixture no longer matches once: {path}: {old!r}'
    added = {module.ROOT / p: t for p, t in extra.items()}

    def read(path, *args, **kwargs):
        if Path(path) in added:
            return added[Path(path)]
        text = original(path, *args, **kwargs)
        for old, new in edits.get(str(Path(path).relative_to(module.ROOT)) if str(path).startswith(str(module.ROOT)) else '', []):
            text = text.replace(old, new)
        return text

    real_tracked, real_exists = module.tracked, Path.exists
    with patch.object(Path, 'read_text', read), \
            patch.object(Path, 'exists', lambda p: p in added or real_exists(p)), \
            patch.object(module, 'tracked', lambda root: real_tracked(root) + list(extra)):
        errors, _, _ = module.check(module.ROOT)
    return errors


def fails(expected, edits=None, extra=None):
    errors = run(edits, extra)
    assert any(expected in e for e in errors), (expected, errors)


def passes(edits=None, extra=None):
    errors = run(edits, extra)
    assert errors == [], errors


def on_page(text):
    return {PAGE: [(ANCHOR, ANCHOR + '\n' + text + '\n')]}


case('baseline')
errors, total, baselined = module.check(module.ROOT)
assert errors == [], errors
assert total == baselined, (total, baselined)
case('present-names-resolve')  # prove the gate can say "present" before trusting a "missing"
passes(on_page('`apply_and_notify`, `MAX_KV_WRITE_BYTES`, `KvStore::index_stripes`, `GossipAgent`, '
               '`CoreCtx::spawn_task()`, `mycelium_core::sim_seam::wall_now_ms`'))

case('renamed-test')
fails(f'{PAGE}: `a_planted_test_that_was_renamed` is not in the code', on_page('`a_planted_test_that_was_renamed`'))
case('renamed-constant')
fails(f'{PAGE}: `MAX_PLANTED_BYTES` is not in the code', on_page('`MAX_PLANTED_BYTES`'))
case('renamed-type')
fails(f'{PAGE}: `PlantedRegistry` is not in the code', on_page('`PlantedRegistry`'))
case('renamed-path-member')
fails(f'{PAGE}: `index_stripez` is not in the code', on_page('`KvStore::index_stripez`'))
case('renamed-call')
fails(f'{PAGE}: `plantedcallgone` is not in the code', on_page('`GossipAgent::plantedcallgone()`'))
case('local-module-named-like-a-crate')  # `http` is a crate and this repository's module: its items are checked
fails(f'{PAGE}: `PLANTED_GONE_PATHS` is not in the code', on_page('`http::PLANTED_GONE_PATHS`'))
case('new-page')
fails('docs/wiki/dev/planted.md: `PlantedRegistry` is not in the code',
      extra={'docs/wiki/dev/planted.md': '# Planted\n\nSee `PlantedRegistry`.\n'})

case('stale-baseline-line')
fails(f'{module.BASELINE}: `{PAGE} PlantedGone` resolves now or is no longer named',
      {module.BASELINE: [(module.HEADER, module.HEADER + f'{PAGE} PlantedGone\n')]})
case('baseline-reason-kept')  # a reason after `#` is not part of the entry
passes({PAGE: [(ANCHOR, ANCHOR + '\n`PlantedExternal`\n')],
        module.BASELINE: [(module.HEADER, module.HEADER + f'{PAGE} PlantedExternal  # a third-party API\n')]})

case('external-crate-path')
passes(on_page('`std::sync::PlantedMissing`, `tokio::sync::PlantedMissing`, `papaya::PlantedMissing`'))
case('fenced-block')
passes(on_page('```rust\nlet x = `PlantedRegistry`;\nPlantedRegistry::new();\n```'))
case('log-page')  # a dated record is exempt
passes(extra={'docs/wiki/dev/.log/2099-01-01-planted.md': '# Planted\n\n`PlantedRegistry`\n'})
case('history-page')  # the delivery ledger is a dated record too
passes({'docs/wiki/dev/history.md': [('# dev/history — the delivery ledger\n',
                                      '# dev/history — the delivery ledger\n\n`PlantedRegistry`\n')]})
case('prose-and-paths')
passes(on_page('`docs/wiki/planted_page_name.md`, `cap/{node}/planted_thing_here`, `--planted-flag-name`, '
               '`make planted`, `PLANTED=1 cargo test`'))
case('name-only-in-a-comment')  # a deleted item a comment still mentions does not keep a page true
fails(f'{PAGE}: `planted_only_in_a_comment_fn` is not in the code',
      {PAGE: [(ANCHOR, ANCHOR + '\n`planted_only_in_a_comment_fn`\n')],
       'mycelium-core/src/lib.rs': [('//! # mycelium-core', '//! # mycelium-core\n// planted_only_in_a_comment_fn')]})

print(f'test-check-identifiers: {len(CASES)} cases passed')
