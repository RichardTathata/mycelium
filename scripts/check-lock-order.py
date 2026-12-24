#!/usr/bin/env python3
"""The lock-order table names every lock the library crates declare, and every lock it names exists.

`docs/wiki/dev/concurrency/lock-order.md` claims completeness over the library crates: `src/`, `mycelium-core/src/`
and every `mycelium-*/src/` (not `examples/`, not a crate's `tests/`, `benches/` or `examples/`). This gate holds the
claim both ways:

  * **code to table** — every `Mutex<…>` or `RwLock<…>` (`std::sync`, `parking_lot`, `tokio::sync`, any path) that is
    the type of a struct field, a tuple-struct field, a `static` or a `type` alias has a row naming it. A field typed
    by a lock alias (`RpcPending`, `SenderLog`, or an alias of one) is a lock field; an alias used by a named field is
    covered by that field's row;
  * **table to code** — every field a row names is declared in the code, so a renamed or removed field leaves no row
    behind; every row names at least one lock, so a lock replaced by an atomic or a lock-free map leaves no row
    behind either; and a named field that is not a lock holds a type whose lock the row also names.

A row names a field in its *Field* cell, or as the `Owner.field:` that opens its *Type* cell: `Owner::field`,
`Owner::{a, b}`, `Owner::a` / `::b`, `module::STATIC`, `Owner.field`; a longer path is read on its last two segments
(`effects::external::Ledger::records` is `Ledger::records`). A bare name in backticks in either cell (`Opened`,
`SharedExternalIssuers`) names a lock alias, static or tuple struct of that name. A named field need not be a lock
itself (`CoreCtx::soft_state_holders` holds a `Registrations`, whose `inner` the row also names). A struck-through
row (`~~…~~`) is retired and names nothing.

Test code needs no row, though a row may name it: a `*_tests.rs` or `tests.rs` file, a file a `#[cfg(test)] mod`
brings in, and any item or field under a `#[cfg(…test…)]` or `#[test]` attribute.

What it does not see: a lock created in a local (`let slot = Arc::new(Mutex::new(…))`), behind a type parameter or a
wrapper type (a field of a struct that contains a lock is not itself a lock), in a macro, in an enum variant, or under a
renamed import (`use std::sync::Mutex as Lock`); two structs of one name in different crates, which share a key
(keys omit the crate); and the flat-acquisition invariant the table records. Those stay with `/wiki-lint`'s sweep
and review.
Run: `python3 scripts/check-lock-order.py`; its suite is `scripts/test-check-lock-order.py`.
"""
from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TABLE = 'docs/wiki/dev/concurrency/lock-order.md'
LOCK = re.compile(r'\b(?:Mutex|RwLock)\s*<')
IDENT = r'[A-Za-z_][A-Za-z0-9_]*'
LEXEME = re.compile(r'''
    //[^\n]*                                   # a line comment
  | /\*.*?\*/                                # a block comment
  | b?r(?P<h>\#*)".*?"(?P=h)                 # a raw string
  | b?"(?:\\.|[^"\\])*"                     # a string
  | b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F]+\}|.)|[^\\'\n])'   # a char literal, not a lifetime
''', re.S | re.X)


def library_file(path: str) -> bool:
    """A library crate's source: the root crate's `src/`, or `src/` of a top-level `mycelium-*` crate."""
    if not path.endswith('.rs'):
        return False
    parts = path.split('/')
    if parts[0] == 'src':
        return True
    return len(parts) > 2 and parts[0].startswith('mycelium-') and parts[1] == 'src'


def strip_comments(text: str) -> str:
    """Blank out comments and the insides of string and char literals, keeping every offset and line, so a lock
    named in prose or in a string is not a field. One regex pass; a nested block comment ends at its first `*/`."""
    def blank(m):
        s = m.group(0)
        return ' ' * len(s) if '\n' not in s else re.sub(r'[^\n]', ' ', s)
    return LEXEME.sub(blank, text)


def matching(text: str, i: int, open_c: str, close_c: str) -> int:
    """Index just past the bracket closing the one at `i`."""
    depth = 0
    for j in range(i, len(text)):
        if text[j] == open_c:
            depth += 1
        elif text[j] == close_c:
            depth -= 1
            if depth == 0:
                return j + 1
    return len(text)


def split_top(body: str, sep: str = ',') -> list[str]:
    """Split on `sep` outside (), [], {} and <> (a `->` is not a closing angle)."""
    parts, depth, cur, i = [], 0, [], 0
    while i < len(body):
        c = body[i]
        if c in '([{<':
            depth += 1
        elif c in ')]}' or (c == '>' and (i == 0 or body[i - 1] != '-')):
            depth -= 1
        if c == sep and depth == 0:
            parts.append(''.join(cur))
            cur = []
        else:
            cur.append(c)
        i += 1
    parts.append(''.join(cur))
    return parts


TEST_CFG = re.compile(r'#\[(?:cfg\(([^\]]*)\)|(?:tokio::)?test\b[^\]]*)\]')


def is_test_cfg(attr: str) -> bool:
    """A `#[cfg(…)]` that holds only under `test` (any `test` not inside `not(…)`), or a `#[test]` attribute."""
    m = TEST_CFG.fullmatch(attr)
    if not m:
        return False
    if m.group(1) is None:
        return True
    expr = re.sub(r'not\s*\([^()]*\)', '', m.group(1))
    return re.search(r'\btest\b', expr) is not None and not expr.strip().startswith('any')


ITEM_HEAD = re.compile(r'(?:\s*#\[[^\]]*\])*\s*(?:pub(?:\s*\([^)]*\))?\s+)?([A-Za-z_][A-Za-z0-9_]*|\{)')
ITEM_WORDS = {'mod', 'fn', 'struct', 'enum', 'union', 'impl', 'trait', 'static', 'const', 'use', 'type', 'extern',
              'unsafe', 'async', 'macro_rules', 'let', '{'}


def test_spans(clean: str) -> list[tuple[int, int]]:
    """The byte ranges of items under a test-only attribute: from the attribute to the item's closing brace or `;`.
    An attribute on a field or a variant is not an item's: its span would run on to the next item's brace, so it is
    left to `declarations`, which reads a field's own attributes."""
    spans = []
    for m in TEST_CFG.finditer(clean):
        if not is_test_cfg(m.group(0)):
            continue
        head = ITEM_HEAD.match(clean, m.end())
        if head and head.group(1) not in ITEM_WORDS and not clean.startswith('!', head.end()):  # a macro is an item
            continue
        brace, semi = clean.find('{', m.end()), clean.find(';', m.end())
        if brace < 0 and semi < 0:
            continue
        if brace < 0 or (0 <= semi < brace):
            spans.append((m.start(), semi + 1))
        else:
            spans.append((m.start(), matching(clean, brace, '{', '}')))
    return spans


def test_modules(path: str, clean: str) -> set[str]:
    """The files a `#[cfg(test)] mod name;` in this file brings in."""
    base = Path(path)
    here = base.parent if base.name in ('mod.rs', 'lib.rs', 'main.rs') else base.with_suffix('')
    out = set()
    for m in re.finditer(rf'(#\[[^\]]*\]\s*)+(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+({IDENT})\s*;', clean):
        if any(is_test_cfg(a) for a in re.findall(r'#\[[^\]]*\]', m.group(0))):
            out |= {str(here / f'{m.group(2)}.rs'), str(here / m.group(2) / 'mod.rs')}
    return out


class Decl:
    """One declaration: a struct field (owner = the struct), a tuple-struct field (name = its index), a `static` or a
    `type` alias (owner = '')."""

    def __init__(self, owner, name, where, ty, test, kind):
        self.owner, self.name, self.where, self.ty, self.test, self.kind = owner, name, where, ty, test, kind

    @property
    def key(self):
        return (self.owner, self.name)

    @property
    def label(self):
        return f'{self.owner}::{self.name}' if self.owner else self.name


def declarations(path: str, clean: str, test_file: bool = False) -> list[Decl]:
    """Every field, static and alias one file declares (`clean`: its text through `strip_comments`), each marked
    test-only or not."""
    spans = test_spans(clean)
    out = []

    def line_of(i: int) -> int:
        return clean.count('\n', 0, i) + 1

    def under_test(i: int) -> bool:
        return test_file or any(a <= i < b for a, b in spans)

    for m in re.finditer(rf'\b(?:struct|union)\s+({IDENT})', clean):
        name, j = m.group(1), m.end()
        if clean[j:j + 1] == '<':
            j = matching(clean, j, '<', '>')
        k = j
        while k < len(clean) and clean[k] in ' \t\n':
            k += 1
        if clean.startswith('where', k):
            k = clean.find('{', k)
            if k < 0:
                continue
        if k < len(clean) and clean[k] == '{':
            end = matching(clean, k, '{', '}')
            offset = k + 1
            for field in split_top(clean[k + 1:end - 1]):
                fm = re.match(rf'\s*((?:#\[[^\]]*\]\s*)*)(?:pub(?:\s*\([^)]*\))?\s+)?({IDENT})\s*:(.*)', field, re.S)
                if fm:
                    test = under_test(m.start()) or any(is_test_cfg(a) for a in re.findall(r'#\[[^\]]*\]', fm.group(1)))
                    out.append(Decl(name, fm.group(2), f'{path}:{line_of(offset + fm.start(2))}', fm.group(3), test, 'field'))
                offset += len(field) + 1
        elif k < len(clean) and clean[k] == '(':
            end = matching(clean, k, '(', ')')
            for index, field in enumerate(split_top(clean[k + 1:end - 1])):
                if field.strip():
                    out.append(Decl(name, str(index), f'{path}:{line_of(k)}', field, under_test(m.start()), 'tuple'))
    for m in re.finditer(rf'\bstatic\s+(?:mut\s+)?({IDENT})\s*:([^=;]*)', clean):
        out.append(Decl('', m.group(1), f'{path}:{line_of(m.start(1))}', m.group(2), under_test(m.start()), 'static'))
    for m in re.finditer(rf'\btype\s+({IDENT})\s*(?:<[^=;]*>)?\s*=([^;]*);', clean):
        out.append(Decl('', m.group(1), f'{path}:{line_of(m.start(1))}', m.group(2), under_test(m.start()), 'alias'))
    return out


def library_sources(root: Path) -> list[str]:
    names = subprocess.check_output(['git', 'ls-files', '--cached', '--others', '--exclude-standard'],
                                    cwd=root, text=True).splitlines()
    return sorted(p for p in names if library_file(p) and (root / p).exists())


class Code:
    """The library crates' declarations: `locks` are the lock-typed ones (through any lock alias), `fields` every
    (owner, name) declared."""

    def __init__(self, root: Path):
        files = {p: strip_comments((root / p).read_text()) for p in library_sources(root)}
        tests = set()
        for path, clean in files.items():
            tests |= test_modules(path, clean)
        decls = []
        for path, clean in files.items():
            test_file = path in tests or re.search(r'(^|/)tests?\.rs$|_tests?\.rs$', path) is not None
            decls += declarations(path, clean, test_file)
        aliases = {d.name for d in decls if d.kind == 'alias' and LOCK.search(d.ty)}
        while True:  # an alias over a lock alias is a lock alias too
            more = {d.name for d in decls if d.kind == 'alias' and d.name not in aliases
                    and any(re.search(rf'\b{re.escape(a)}\b', d.ty) for a in aliases)}
            if not more:
                break
            aliases |= more
        self.aliases = aliases

        def locky(d):
            return d.kind == 'alias' and d.name in aliases or d.kind != 'alias' and (
                LOCK.search(d.ty) or any(re.search(rf'\b{re.escape(a)}\b', d.ty) for a in aliases))
        self.locks = {}
        for d in decls:
            if locky(d):
                self.locks.setdefault(d.key, d)
        self.fields = {d.key for d in decls}
        self.types = {}
        for d in decls:
            self.types.setdefault(d.key, d.ty)


def named(cells: list[str]) -> tuple[list[tuple[str, str]], list[str]]:
    """What a row names: (owner, name) paths from its Field cell and its Type cell's leading `Owner.field:`, and the
    single names (`Opened`, `SharedExternalIssuers`) in backticks in either cell, which count only if they are a lock."""
    field, kind = cells[1], cells[2] if len(cells) > 2 else ''
    pairs, singles = [], []
    for span in re.findall(r'`([^`]+)`', field):
        span = re.sub(r'<.*', '', span).strip()
        group = re.match(rf'((?:{IDENT}::)*)({IDENT})::\{{([^}}]*)\}}$', span)
        if group:
            pairs += [(group.group(2), f.strip()) for f in group.group(3).split(',') if f.strip()]
            continue
        if re.match(rf'(?:{IDENT}::)*{IDENT}(?:::{IDENT}|\.{IDENT})$', span):
            segs = re.split(r'::|\.', span)
            last, owner = segs[-1], segs[-2]
            pairs.append(('', last) if owner[:1].islower() and '.' not in span else (owner, last))
            continue
        tail = re.match(rf'::({IDENT})$', span)
        if tail and pairs and pairs[-1][0]:
            pairs.append((pairs[-1][0], tail.group(1)))
    lead = re.match(rf'`({IDENT})\.({IDENT}):', kind)
    if lead:
        pairs.append((lead.group(1), lead.group(2)))
    for span in re.findall(r'`([^`]+)`', field + ' ' + kind):
        singles += re.findall(rf'^({IDENT})$', re.sub(r'<.*', '', span).strip())
    return pairs, singles


def rows(text: str) -> list[tuple[str, list[str], int]]:
    """(number, cells, line) for each row of the table — a line starting `| <digits> |`."""
    out = []
    for lineno, line in enumerate(text.splitlines(), 1):
        m = re.match(r'\|\s*(\d+)\s*\|', line)
        if m:
            out.append((m.group(1), [c.strip() for c in line.strip().strip('|').split('|')], lineno))
    return out


def check(root: Path) -> tuple[list[str], int, int]:
    errors, covered = [], set()
    code = Code(root)
    table_rows = rows((root / TABLE).read_text())
    for number, cells, lineno in table_rows:
        if len(cells) < 3:
            errors.append(f'{TABLE}:{lineno}: row {number} has fewer than three cells')
            continue
        if cells[1].startswith('~~'):
            continue  # retired: the number is kept, the row names nothing
        pairs, singles = named(cells)
        hits, wrappers = 0, []
        for owner, name in pairs:
            key = (owner, name) if owner else next((k for k in code.fields if k == ('', name)), None)
            if key is None or key not in code.fields:
                label = f'{owner}::{name}' if owner else name
                errors.append(f'{TABLE}:{lineno}: row {number} names `{label}`, which no library crate declares')
                continue
            if key in code.locks:
                hits += 1
            else:
                wrappers.append(key)
            covered.add(key)
            ty = getattr(code.locks.get(key), 'ty', None) or ''
            covered.update(('', a) for a in code.aliases if re.search(rf'\b{re.escape(a)}\b', ty))
        for single in singles:
            for key in code.locks:
                if key == ('', single) or (key[0] == single and key[1].isdigit()):
                    covered.add(key)
                    hits += 1
        if not hits:
            errors.append(f'{TABLE}:{lineno}: row {number} names no lock the library crates declare')
            continue
        owners = {k[0] for k in covered_here(pairs, code) if k[0]}
        for key in wrappers:  # a named field that is not a lock holds a type whose lock the row names
            if not any(re.search(rf'\b{re.escape(o)}\b', code.types[key]) for o in owners):
                errors.append(f'{TABLE}:{lineno}: row {number} names `{key[0]}::{key[1]}`, which is not a Mutex or '
                              f'RwLock and holds no type whose lock the row names')
    for key, d in sorted(code.locks.items(), key=lambda kv: kv[1].where):
        if key in covered or d.test:
            continue
        if d.kind == 'alias' and any(key == ('', a) for a in code.aliases) and covered_by_field(d, code, covered):
            continue
        errors.append(f'{d.where}: `{d.label}` is a Mutex or RwLock with no row in {TABLE}')
    return errors, sum(not d.test for d in code.locks.values()), len(table_rows)


def covered_here(pairs, code: Code) -> list[tuple[str, str]]:
    """The lock fields among a row's named pairs."""
    return [p for p in pairs if p in code.locks]


def covered_by_field(alias: Decl, code: Code, covered: set) -> bool:
    """A lock alias is covered when a covered field's type names it."""
    return any(re.search(rf'\b{re.escape(alias.name)}\b', code.locks[k].ty) for k in covered if k in code.locks)


if __name__ == '__main__':
    errors, locks, table_rows = check(ROOT)
    for error in errors:
        print(error, file=sys.stderr)
    print(f'check-lock-order: {locks} locks declared outside test code, {table_rows} rows, {len(errors)} failures')
    sys.exit(bool(errors))
