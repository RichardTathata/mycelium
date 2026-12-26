#!/usr/bin/env python3
"""Nothing signs or verifies outside the one place: `mycelium-core/src/sig.rs` (docs/reference/signatures.md).

Two halves, one baseline (`scripts/signature-sites-baseline.txt`, `<count> <path> <what>` a line):

  --rust   by type: clippy's `disallowed_methods`, with the list in `scripts/signature-sites/clippy.toml` and nothing
           else, over every target of the workspace (tests, benches, examples and `examples/coop` included) with every
           feature on, and over each project in `templates/`. A Rust project neither of the two reaches must not name a
           signing crate or function at all.
  --text   by reading: every Python file (its syntax tree), every TypeScript and JavaScript file, and `openssl` signing
           in shell scripts.

With no argument, both. The count for each file and function must be **exactly** the baseline's: one more is a new site;
one fewer is a line somebody must take out, so the list only shrinks. `--update-baseline` rewrites the lines of the halves
that ran. `scripts/test-check-signature-sites.py` plants a violation of each kind.

What it does not see, stated: a site exchanged for another of the same function in the same file (the count is equal);
Rust under a `cfg` that is off when every feature is on, or another operating system's; a documentation example; a
signature made by calling a program other than `openssl`; in TypeScript, code after ` //` inside a string.
"""
from __future__ import annotations

import ast
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BASELINE = 'scripts/signature-sites-baseline.txt'
HOME = ('mycelium-core/src/sig.rs', 'mycelium-core/src/sig/')
CONF = 'scripts/signature-sites'
PROVISIONAL = '--cfg mycelium_unstable_provisional_oids'
Sites = Counter  # (path, what) -> count

# A Rust project outside the workspace and `templates/` is not linted, so it may not hold any of these words.
UNLINTED_WORDS = re.compile(r'ed25519|aws[_-]lc[_-]rs|\bring\s*(?:::|=)|jsonwebtoken|\bp256\b|\bsign_bytes\b|\bverify_bytes\b|\bsign_with_identity\b')


def tracked(root: Path, *patterns: str) -> list[str]:
    out = subprocess.check_output(['git', 'ls-files', '--cached', '--others', '--exclude-standard', *patterns], cwd=root, text=True)
    return [p for p in out.splitlines() if (root / p).is_file()]


# ── Rust ─────────────────────────────────────────────────────────────────────────────────────

def clippy(manifest: Path, args: list[str], lint_conf: Path) -> list[tuple[Path, int, int, str]]:
    """Every site clippy names in this project: (file, line, column, function). A failed build fails the check."""
    env = dict(os.environ, CLIPPY_CONF_DIR=str(lint_conf), RUSTFLAGS=f"{os.environ.get('RUSTFLAGS', '')} {PROVISIONAL}".strip())
    cmd = ['cargo', 'clippy', '--manifest-path', str(manifest), *args, '--all-targets', '--message-format=json', '--',
           '-A', 'clippy::all', '--force-warn', 'clippy::disallowed_methods']
    run = subprocess.run(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    found, broken, errors = set(), [], []
    for line in run.stdout.splitlines():
        if not line.startswith('{'):
            continue
        record = json.loads(line)
        if record.get('reason') != 'compiler-message':
            continue
        message = record['message']
        if 'invalid' in message['message'] or 'does not refer to' in message['message']:
            broken.append(message['message'])  # a line of clippy.toml names nothing: it would watch nothing
        if message['level'] == 'error':
            errors.append(message['rendered'])
        if (message.get('code') or {}).get('code') != 'clippy::disallowed_methods':
            continue
        name = re.search(r'`([^`]+)`', message['message']).group(1)
        span = next(s for s in message['spans'] if s['is_primary'])
        while span.get('expansion') and not (base_of(record, span) / span['file_name']).is_file():
            span = span['expansion']['span']
        found.add(((base_of(record, span) / span['file_name']).resolve(), span['line_start'], span['column_start'], name))
    if run.returncode != 0 or broken:
        sys.exit(f"check-signature-sites: clippy failed on {manifest}\n" + '\n'.join(sorted(set(broken)) or errors or [run.stderr[-6000:]]))
    return sorted(found)


def base_of(record: dict, span: dict) -> Path:
    """Diagnostics name a file from the workspace's root, which is at or above the package's."""
    here = Path(record['manifest_path']).parent
    for base in (here, *here.parents):
        if (base / span['file_name']).is_file():
            # The outermost match: `src/lib.rs` exists in the package and in the workspace's root package.
            root = next((b for b in (here, *here.parents) if (b / 'Cargo.lock').is_file()), base)
            return root if (root / span['file_name']).is_file() else base
    return here


def rust_sites(root: Path) -> tuple[Sites, list[str]]:
    root = root.resolve()
    sites, faults = Counter(), []
    for file, _, _, what in clippy(root / 'Cargo.toml', ['--workspace', '--all-features'], root / CONF):
        sites[(str(file.relative_to(root)), what)] += 1
    projects = tracked(root, 'templates/**/Cargo.toml')
    if not projects:
        faults.append('templates/: no Cargo.toml found; the templates were not linted')
    with tempfile.TemporaryDirectory() as tmp:
        for manifest in projects:
            project = Path(manifest).parent
            copy = Path(tmp).resolve() / project.name
            shutil.copytree(root / project, copy)
            text = (copy / 'Cargo.toml').read_text()
            text, n = re.subn(r'^mycelium = \{ git = [^,]*, tag = [^,]*,', f'mycelium = {{ path = "{root}",', text, flags=re.M)
            if n != 1:
                faults.append(f'{manifest}: its `mycelium` dependency is not the git tag this check rewrites to a path')
                continue
            (copy / 'Cargo.toml').write_text(text)
            shutil.copy(root / 'Cargo.lock', copy / 'Cargo.lock')
            for file, _, _, what in clippy(copy / 'Cargo.toml', [], root / CONF):
                if copy in file.parents:
                    sites[(str(project / file.relative_to(copy)), what)] += 1
    faults += unlinted_projects(root, projects)
    return outside_home(sites), faults


def unlinted_projects(root: Path, linted: list[str]) -> list[str]:
    """Every other Cargo project in the tree: outside both lints, so it may hold no signing at all."""
    meta = json.loads(subprocess.check_output(['cargo', 'metadata', '--no-deps', '--format-version', '1', '--manifest-path', str(root / 'Cargo.toml')], text=True))
    members = {str(Path(p['manifest_path']).resolve().relative_to(root)) for p in meta['packages']}
    faults = []
    for manifest in tracked(root, '*Cargo.toml'):
        if manifest in members or manifest in linted:
            continue
        for path in tracked(root, f'{Path(manifest).parent}/**.rs', manifest):
            for n, line in enumerate((root / path).read_text().splitlines(), 1):
                if UNLINTED_WORDS.search(line):
                    faults.append(f'{path}:{n}: names signing code, and no lint reaches this project: {line.strip()[:100]}')
    return faults


# ── Python, TypeScript, shell ────────────────────────────────────────────────────────────────

PY_MODULES = re.compile(r'^(cryptography\.hazmat\.primitives\.(asymmetric|hmac|cmac)|nacl|ed25519|ecdsa|hmac|jwt|jose|joserfc|authlib|oqs|rsa|Crypto\.(Signature|PublicKey|Hash\.HMAC))(\.|$)')
JS_CALLS = [
    ('.sign()', re.compile(r'(?:\.|\?\.)\s*sign\s*(?:\?\.)?\s*\(')),
    ('.verify()', re.compile(r'(?:\.|\?\.)\s*verify\s*(?:\?\.)?\s*\(')),
    ('sign()', re.compile(r'(?<![\w$.])sign\s*\(')),
    ('verify()', re.compile(r'(?<![\w$.])verify\s*\(')),
    ('createSign()', re.compile(r'\bcreateSign\s*\(')),
    ('createVerify()', re.compile(r'\bcreateVerify\s*\(')),
    ('createHmac()', re.compile(r'\bcreateHmac\s*\(')),
    ('["sign"]', re.compile(r'\[\s*["\'`](?:sign|verify)["\'`]\s*\]')),
]
JS_IMPORT = re.compile(r'(?:import\s+(?P<names>[^;]*?)\s+from\s+|(?P<req>[^;\n]*?)\b(?:require|import)\s*\(\s*)["\'](?:node:)?crypto["\']')
JS_HARMLESS = {'createHash', 'randomUUID', 'randomBytes', 'timingSafeEqual', 'type', 'const', 'let'}
SHELL = re.compile(r'\bopenssl\s+(?:pkeyutl|rsautl|dgst|cms|smime)\b[^\n]*\s-(?:sign|verify|hmac)|\bopenssl\s+(?:pkeyutl|dgst)\b[^\n]*\\$', re.M)


def python_sites(text: str) -> Counter:
    out = Counter()
    tree = ast.parse(text)
    for node in ast.walk(tree):
        if isinstance(node, ast.Call):
            f = node.func
            if isinstance(f, ast.Attribute) and f.attr in ('sign', 'verify'):
                out[f'.{f.attr}()'] += 1
            elif isinstance(f, ast.Name) and f.id == 'getattr' and any(isinstance(a, ast.Constant) and a.value in ('sign', 'verify') for a in node.args):
                out['getattr'] += 1
        elif isinstance(node, ast.Import):
            for a in node.names:
                if PY_MODULES.match(a.name):
                    out[f'import {a.name}'] += 1
        elif isinstance(node, ast.ImportFrom) and node.module and not node.level:
            for a in node.names:
                if PY_MODULES.match(f'{node.module}.{a.name}'):
                    out[f'import {node.module}.{a.name}'] += 1
        elif isinstance(node, (ast.List, ast.Tuple)):
            words = [e.value for e in node.elts if isinstance(e, ast.Constant) and isinstance(e.value, str)]
            if 'openssl' in words and {'pkeyutl', 'dgst', 'rsautl'} & set(words):
                out['openssl'] += 1
    return out


def js_sites(text: str) -> Counter:
    text = re.sub(r'/\*.*?\*/', lambda m: '\n' * m.group().count('\n'), text, flags=re.S)
    text = re.sub(r'(^|\s)//[^\n]*', r'\1', text)
    out = Counter()
    for what, pattern in JS_CALLS:
        if n := len(pattern.findall(text)):
            out[what] += n
    for m in JS_IMPORT.finditer(text):
        names = m.group('names') or m.group('req') or '*'
        words = set(re.findall(r'[A-Za-z_$*][\w$]*', names))
        if '{' not in names or words - JS_HARMLESS:
            out['import crypto'] += 1
    return out


def text_sites(root: Path) -> tuple[Sites, list[str]]:
    sites, faults = Counter(), []
    readers = [(('*.py',), python_sites), (('*.ts', '*.tsx', '*.mts', '*.js', '*.mjs', '*.cjs', '*.jsx'), js_sites),
               (('*.sh',), lambda t: Counter({'openssl': n}) if (n := len(SHELL.findall(t))) else Counter())]
    for patterns, read in readers:
        paths = tracked(root, *patterns)
        if not paths:
            faults.append(f'no {patterns[0]} file found: nothing was read')
        for path in paths:
            if path in ('scripts/check-signature-sites.py', 'scripts/test-check-signature-sites.py'):
                continue  # these hold the words they look for
            try:
                found = read((root / path).read_text())
            except (SyntaxError, UnicodeDecodeError) as e:
                faults.append(f'{path}: cannot be read ({e})')
                continue
            for what, n in found.items():
                sites[(path, what)] += n
    return outside_home(sites), faults


# ── The baseline ─────────────────────────────────────────────────────────────────────────────

def outside_home(sites: Sites) -> Sites:
    return Counter({k: n for k, n in sites.items() if not k[0].startswith(HOME)})


def half(path: str) -> str:
    return 'rust' if path.endswith('.rs') else 'text'


def read_baseline(root: Path) -> tuple[list[str], Sites]:
    comments, sites = [], Counter()
    for line in (root / BASELINE).read_text().splitlines():
        if line.startswith('#') or not line.strip():
            comments.append(line)
            continue
        count, path, what = line.split(' ', 2)
        if (path, what) in sites or int(count) < 1:
            sys.exit(f'check-signature-sites: {BASELINE}: {line!r} is listed twice, or counts nothing')
        sites[(path, what)] = int(count)
    return comments, sites


def differences(found: Sites, listed: Sites) -> list[str]:
    out = []
    for key in sorted(found.keys() | listed.keys()):
        have, want = found[key], listed[key]
        path, what = key
        if have > want:
            out.append(f'NEW {path}: {what} {have} times, the baseline has {want}. Sign and verify through `sig` (docs/reference/signatures.md)')
        elif have < want:
            out.append(f'GONE {path}: {what} {have} times, the baseline has {want}. Lower its line in {BASELINE}, or take it out')
    return out


def check(root: Path, halves: list[str], update: bool) -> int:
    comments, listed = read_baseline(root)
    found, faults = Counter(), []
    for name in halves:
        sites, more = {'rust': rust_sites, 'text': text_sites}[name](root)
        found += sites
        faults += more
    if update and not faults:
        found += Counter({k: n for k, n in listed.items() if half(k[0]) not in halves})
        lines = [f'{n} {path} {what}' for (path, what), n in sorted(found.items())]
        (root / BASELINE).write_text('\n'.join([*comments, *lines]) + '\n')
        print(f'{len(lines)} lines, {sum(found.values())} sites written to {BASELINE}')
        return 0
    faults += differences(found, Counter({k: n for k, n in listed.items() if half(k[0]) in halves}))
    for fault in faults:
        print(fault)
    if faults:
        print(f'check-signature-sites: {len(faults)} fault(s)')
        return 1
    print(f"check-signature-sites: {' and '.join(halves)}: {sum(found.values())} sites, all in the baseline")
    return 0


def main(argv: list[str]) -> int:
    known = {'--rust', '--text', '--update-baseline', '--root'}
    root = ROOT
    if '--root' in argv:
        i = argv.index('--root')
        root = Path(argv[i + 1])
        argv = argv[:i] + argv[i + 2:]
    if set(argv) - known:
        print(__doc__)
        return 2
    halves = [h for h in ('rust', 'text') if f'--{h}' in argv] or ['rust', 'text']
    return check(root, halves, '--update-baseline' in argv)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
