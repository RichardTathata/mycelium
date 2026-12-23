#!/usr/bin/env python3
"""Mutation checks: a lock with no row, or a row naming nothing the code declares, must fail the lock-order gate, and
the unmutated repository must pass it. --list: its cases."""
import importlib.util
import sys
from pathlib import Path
from unittest.mock import patch

# Verification policy rule 3: each case prints `@@case@@ <suite>::<case>` as it starts; --list names them all.
SUITE = 'scripts/test-check-lock-order.py'
CASES = ['baseline',
         # code to table
         'unrowed-field', 'unrowed-parking-lot-field', 'unrowed-tokio-field', 'unrowed-tuple-field', 'unrowed-static',
         'unrowed-alias-field', 'unrowed-companion-field', 'removed-row', 'unrowed-after-test-field',
         # table to code
         'row-names-renamed-field', 'row-names-renamed-group-member', 'row-names-nothing', 'row-field-no-longer-a-lock',
         'row-names-a-non-lock-beside-a-lock',
         # text the gate must not read as a lock (each a positive baseline)
         'lock-in-comment', 'lock-in-string', 'test-module-lock', 'test-field-lock', 'test-file-lock', 'example-lock',
         'retired-row']
if sys.argv[1:] == ['--list']:
    for c in CASES:
        print(f'@@case-list@@ {SUITE}::{c}')
    sys.exit(0)


def case(name):
    assert name in CASES, name
    print(f'@@case@@ {SUITE}::{name}', flush=True)


spec = importlib.util.spec_from_file_location('lock_order', Path(__file__).with_name('check-lock-order.py'))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
original = Path.read_text
TABLE = module.TABLE
LIB = 'mycelium-core/src/lib.rs'


def run(edits=None, extra=None):
    """The gate's errors with `edits` ({path: [(old, new)]}) applied to the files it reads, and `extra` files
    ({path: text}) added to the tree."""
    edits, extra = edits or {}, extra or {}
    targets = {module.ROOT / p: e for p, e in edits.items()}
    for path, pairs in edits.items():
        text = original(module.ROOT / path)
        for old, _ in pairs:
            assert text.count(old) == 1, f'fixture no longer matches once: {path}: {old!r}'

    def read(path, *args, **kwargs):
        if Path(path) in {module.ROOT / p for p in extra}:
            return extra[str(Path(path).relative_to(module.ROOT))]
        text = original(path, *args, **kwargs)
        for old, new in targets.get(Path(path), []):
            text = text.replace(old, new)
        return text

    real_exists = Path.exists
    real_sources = module.library_sources

    def sources(root):
        return sorted(set(real_sources(root)) | {p for p in extra if module.library_file(p)})

    table_only = not extra and set(edits) <= {TABLE}  # the code is unchanged: reuse its one parse
    with patch.object(Path, 'read_text', read), \
            patch.object(Path, 'exists', lambda p: p in {module.ROOT / q for q in extra} or real_exists(p)), \
            patch.object(module, 'library_sources', sources), \
            patch.object(module, 'Code', (lambda root: CODE) if table_only else module.Code):
        errors, _, _ = module.check(module.ROOT)
    return errors


def fails(expected, edits=None, extra=None):
    errors = run(edits, extra)
    assert any(expected in e for e in errors), (expected, errors)


def passes(edits=None, extra=None):
    errors = run(edits, extra)
    assert errors == [], errors


def plant(code):
    """Append `code` to a library file."""
    return {LIB: [(LIB_ANCHOR, LIB_ANCHOR + '\n' + code + '\n')]}


LIB_ANCHOR = '//! # mycelium-core'

CODE = module.Code(module.ROOT)

case('baseline')
errors, locks, rows = module.check(module.ROOT)
assert errors == [], errors
assert locks > 50 and rows > 50, (locks, rows)

case('unrowed-field')
fails('`PlantedHolder::gate` is a Mutex or RwLock with no row',
      plant('pub struct PlantedHolder {\n    count: u64,\n    pub(crate) gate: std::sync::Mutex<()>,\n}'))
case('unrowed-parking-lot-field')
fails('`PlantedHolder::view` is a Mutex or RwLock with no row',
      plant('struct PlantedHolder<T: Clone> where T: Send {\n    view: parking_lot::RwLock<\n        Vec<T>,\n    >,\n}'))
case('unrowed-tokio-field')
fails('`PlantedHolder::owner` is a Mutex or RwLock with no row',
      plant('struct PlantedHolder {\n    #[allow(dead_code)]\n    owner: Arc<tokio::sync::Mutex<HashMap<String, (u8, u8)>>>,\n}'))
case('unrowed-tuple-field')
fails('`PlantedHolder::1` is a Mutex or RwLock with no row', plant('struct PlantedHolder(u8, Arc<Mutex<u8>>);'))
case('unrowed-static')
fails('`PLANTED_LOCK` is a Mutex or RwLock with no row',
      plant('static PLANTED_LOCK: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());'))
case('unrowed-alias-field')  # a field typed by a lock alias is a lock, through an alias of the alias too
fails('`PlantedHolder::held` is a Mutex or RwLock with no row',
      plant('type PlantedInner = std::sync::Mutex<u8>;\ntype PlantedShared = Arc<PlantedInner>;\n'
            'struct PlantedHolder { held: PlantedShared }'))
case('unrowed-companion-field')
fails('mycelium-planted/src/lib.rs:1: `Planted::gate` is a Mutex or RwLock with no row',
      extra={'mycelium-planted/src/lib.rs': 'struct Planted { gate: std::sync::Mutex<()> }\n'})
case('unrowed-after-test-field')  # a field's test attribute covers that field, not the next item
fails('`PlantedAfter::gate` is a Mutex or RwLock with no row',
      plant('struct PlantedBefore {\n    #[cfg(test)]\n    hook: u8,\n    n: u8,\n}\n'
            'struct PlantedAfter { gate: std::sync::Mutex<()> }'))
case('removed-row')
fails('`KvStore::index_stripes` is a Mutex or RwLock with no row',
      {TABLE: [('| 7 | `KvStore::index_stripes` |', '| 7 | the index stripes |')]})

case('row-names-renamed-field')
fails('row 7 names `KvStore::index_stripez`, which no library crate declares',
      {TABLE: [('| 7 | `KvStore::index_stripes` |', '| 7 | `KvStore::index_stripez` |')]})
case('row-names-renamed-group-member')
fails('row 26 names `TupleSpace::planted_gone`, which no library crate declares',
      {TABLE: [('`TupleSpace::{store, primary_reg,', '`TupleSpace::{store, planted_gone, primary_reg,')]})
case('row-names-nothing')
fails('row 90 names no lock the library crates declare',
      {TABLE: [('\n\n**Scope: the full workspace**',
                '\n| 90 | a planted lock | a mutex | nowhere | prose only |\n\n**Scope: the full workspace**')]})

case('row-field-no-longer-a-lock')  # a lock replaced by an atomic leaves its row behind
fails('row 7 names no lock the library crates declare',
      {'mycelium-core/src/store.rs': [('pub index_stripes:     Arc<[Mutex<()>; INDEX_STRIPES]>,',
                                       'pub index_stripes:     Arc<[std::sync::atomic::AtomicU64; INDEX_STRIPES]>,')]})
case('row-names-a-non-lock-beside-a-lock')  # each field a row names is a lock, or holds the type whose lock it names
fails('row 7 names `KvStore::cap_ns_index`, which is not a Mutex or RwLock',
      {TABLE: [('| 7 | `KvStore::index_stripes` |', '| 7 | `KvStore::index_stripes`, `KvStore::cap_ns_index` |')]})

case('lock-in-comment')
passes(plant('// struct PlantedHolder { gate: std::sync::Mutex<()> }\n/* struct PlantedOther { gate: Mutex<()> } */'))
case('lock-in-string')
passes(plant('const PLANTED_TEXT: &str = "struct PlantedHolder { gate: Mutex<()> }";'))
case('test-module-lock')  # test code needs no row
passes(plant('#[cfg(test)]\nmod planted_tests {\n    struct PlantedHolder { gate: std::sync::Mutex<()> }\n'
             '    static PLANTED_LOCK: std::sync::Mutex<u8> = std::sync::Mutex::new(0);\n}'))
case('test-field-lock')
passes(plant('struct PlantedHolder {\n    #[cfg(test)]\n    hook: std::sync::Mutex<Option<u8>>,\n}'))
case('test-file-lock')
passes(extra={'src/planted_tests.rs': 'struct PlantedHolder { gate: std::sync::Mutex<()> }\n'})
case('example-lock')  # examples/ is outside the claim
passes(extra={'examples/planted.rs': 'struct PlantedHolder { gate: std::sync::Mutex<()> }\n'})
case('retired-row')  # a struck-through row names nothing and needs no lock
passes({TABLE: [('\n\n**Scope: the full workspace**',
                 '\n| 90 | ~~`Planted::gone`~~ — retired | — | — | — |\n\n**Scope: the full workspace**')]})

print(f'test-check-lock-order: {len(CASES)} cases passed')
