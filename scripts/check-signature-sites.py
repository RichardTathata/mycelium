#!/usr/bin/env python3
"""Nothing signs or verifies outside the one place: `mycelium-core/src/sig.rs` (docs/reference/signatures.md).

Two halves, one baseline (`scripts/signature-sites-baseline.txt`, `<count> <path> <what>` a line, then `  # <reason>` if
it has one):

  --rust   by type: clippy's `disallowed_methods`, with the list in `scripts/signature-sites/clippy.toml` and nothing
           else, over every target of the workspace (tests, benches, examples and `examples/coop` included) with every
           feature on, and over each project in `templates/`. A Rust project neither of the two reaches must not name a
           signing crate or function at all.
  --text   by reading: every Python file (its syntax tree), every TypeScript and JavaScript file, and `openssl` signing
           in shell scripts. It counts a mention of a `.sign` or `.verify` attribute, called or not, and an import of a
           package that signs.

With no argument, both. The count for each file and function must be **exactly** the baseline's: one more is a new site;
one fewer is a line somebody must lower or take out. `--update-baseline` rewrites the lines of the halves that ran and
keeps their reasons.

`--base REF` compares the baseline itself with the one where this branch left REF, and nothing else: a line that one does
not have, or whose count is higher, needs a reason of its own: not the one it had, not one any line had there, and not one this change also gives a line
of another file, whatever the case, spaces and punctuation. **That a reason is there is all this can tell; whether it is a
good one is for the person who reads the change.** So a line can be added, but not in silence. CI
passes the commit a change is merged onto. `scripts/test-check-signature-sites.py` plants a violation of each kind.

What the check does not see:

  * a site exchanged for another of the same function in the same file (the count is equal);
  * Rust under a `cfg` that is off when every feature is on, or another operating system's; a documentation example;
  * a signature made by a program other than `openssl`, or by a package this file does not list;
  * in Python and TypeScript, a name put together at run time (`c["si" + "gn"]`, an import of a variable), and a function
    of a listed package under another name, past the import that brought it in;
  * in TypeScript, `const { sign } = crypto.subtle`, until the call; and a `.sign` before a `:`, as in `c ? key.sign : g`,
    which reads as a property's name;
  * in TypeScript, what a regular expression makes look like a comment: `/^https?:\\/\\//` hides the rest of its line, and
    `/[/*]/` everything to the next `*/` (with none after it, the file is a fault);
  * a certificate signed with rcgen's `self_signed` or `signed_by` (X.509's form, not a record's);
  * in Rust, how often: a macro's body counts once, however many places call the macro;
  * a call of an SDK's own signer by a name of its own (`prove_possession`).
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
UNLINTED_WORDS = re.compile(r'ed25519|aws[_-]lc[_-]rs|\bring\s*(?:::|=)|jsonwebtoken|\bp256\b|\bsign_bytes\b|\bverify_bytes\b|\bunenveloped\b')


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

# Packages that sign, verify or load a private key. Of `cryptography`, everything but the exceptions and the hashes.
PY_MODULES = re.compile(
    r'^(cryptography(?!\.exceptions\b|\.hazmat\.primitives\.hashes\b|\.__version__\b)|nacl|pysodium|libnacl|ed25519\w*|pure25519|ecdsa|fastecdsa|starkbank|coincurve|secp256k1'
    r'|hmac|jwt|jose|joserfc|josepy|jwcrypto|authlib|itsdangerous|rsa|Crypto|Cryptodome|M2Crypto|OpenSSL|oqs|pqcrypto|dilithium_py|mldsa\w*'
    r'|gnupg|pgpy|sigstore|gmssl|oscrypto)(\.|$)')
PY_HARMLESS = {'cryptography.hazmat.primitives.hashes', 'cryptography.exceptions'}
ATTRIBUTE = re.compile(r'(sign|verify)(_(digest|message|prehashed|deterministic|recoverable|strict|async))?')
OPENSSL = {'pkeyutl', 'rsautl'}
JS_PACKAGES = re.compile(
    r'^(tweetnacl\S*|@noble/\S+|@stablelib/(ed25519|p256|hmac|nacl)\S*|@peculiar/\S+|@scure/\S+|jose|jose/\S+|jsonwebtoken|jws|jwa|njwt|elliptic|libsodium\S*|sodium-\S+'
    r'|node-forge|node-rsa|jsrsasign|secp256k1|ed25519\S*|noble-\S+|supercop\S*|crypto-js\S*|openpgp|sshpk|http-signature|pkijs|webcrypto-\S+|dilithium\S*|@openpgp/\S+)$')
JS_REFERENCES = [
    ('.sign', re.compile(r'(?:\.|\?\.)\s*sign(?:Async|Sync|Digest|Detached|Recoverable)?\b(?!\s*:)')),
    ('.verify', re.compile(r'(?:\.|\?\.)\s*verify(?:Async|Sync|Digest|Detached|Recoverable)?\b(?!\s*:)')),
    ('sign()', re.compile(r'(?<![\w$.])sign(?:Async|Sync)?\s*\(')),
    ('verify()', re.compile(r'(?<![\w$.])verify(?:Async|Sync)?\s*\(')),
    ('createSign()', re.compile(r'\bcreateSign\b')),
    ('createVerify()', re.compile(r'\bcreateVerify\b')),
    ('createHmac()', re.compile(r'\bcreateHmac\b')),
    ('"sign"', re.compile(r'(["\'`])(?:sign|verify)\1')),
]
JS_MODULE = r'\s*["\'`](?P<module>[^"\'`\s]+)["\'`]'
JS_FROM = re.compile(r'\b(?:import|export)\b(?P<names>[^;"\'`]*?)\bfrom' + JS_MODULE)
JS_LOAD = re.compile(r'(?P<names>[^;\n]*?)(?:\b(?:require|import|getBuiltinModule|resolve)\s*\(|\bimport\b)' + JS_MODULE)
JS_HARMLESS = {'createHash', 'randomUUID', 'randomBytes', 'timingSafeEqual', 'type', 'const', 'let', 'var', 'await'}
SHELL = re.compile(r'\bopenssl\s+(?:pkeyutl|rsautl|dgst|cms|smime)\b[^\n]*\s-(?:sign|verify|hmac)|\bopenssl\s+(?:pkeyutl|dgst)\b[^\n]*\\$', re.M)


def python_sites(text: str) -> Counter:
    out = Counter()

    def module(name: object) -> None:
        if isinstance(name, str) and PY_MODULES.match(name) and name not in PY_HARMLESS:
            out[f'import {name}'] += 1

    tree = ast.parse(text)
    for node in ast.walk(tree):
        if isinstance(node, ast.Attribute) and ATTRIBUTE.fullmatch(node.attr):
            out[f'.{node.attr}'] += 1
        elif isinstance(node, ast.Call):
            f = node.func
            name = f.id if isinstance(f, ast.Name) else f.attr if isinstance(f, ast.Attribute) else ''
            words = [a.value for a in [*node.args, *(k.value for k in node.keywords)] if isinstance(a, ast.Constant)]
            if name in ('getattr', 'attrgetter', 'methodcaller') and any(isinstance(w, str) and ATTRIBUTE.fullmatch(w) for w in words):
                out['getattr'] += 1
            if name in ('import_module', '__import__', 'find_spec', 'importorskip'):
                for word in words:
                    module(word)
        elif isinstance(node, ast.Import):
            for a in node.names:
                module(a.name)
        elif isinstance(node, ast.ImportFrom) and node.module and not node.level:
            for a in node.names:
                # `from cryptography import exceptions` names a harmless one, `from … import hazmat` does not.
                module(node.module if node.module in PY_HARMLESS else f'{node.module}.{a.name}')
        elif isinstance(node, (ast.List, ast.Tuple)):
            words = {e.value for e in node.elts if isinstance(e, ast.Constant) and isinstance(e.value, str)}
            if OPENSSL & words or 'dgst' in words and {'-sign', '-verify', '-hmac'} & words:
                out['openssl'] += 1
        elif isinstance(node, ast.Constant) and isinstance(node.value, str) and SHELL.search(node.value):
            out['openssl'] += 1
    return out


def without_comments(text: str) -> str:
    """TypeScript with its comments blanked, a quoted `//` left alone. A quote inside a regular expression can mislead it about
    where the next comment or string starts."""
    out, i, quote = [], 0, ''
    while i < len(text):
        two = text[i:i + 2]
        if quote:
            if text[i] == '\\':
                out.append(two)
                i += 2
                continue
            if text[i] == quote or text[i] == '\n' and quote != '`':
                quote = ''
        elif two == '//':
            i = text.find('\n', i) if '\n' in text[i:] else len(text)
            continue
        elif two == '/*':
            end = text.find('*/', i + 2) + 2
            if end < 2:
                raise ValueError(f"line {text.count(chr(10), 0, i) + 1}: a `/*` with no `*/`: what follows would not be read")
            out.append(' ' + '\n' * text.count('\n', i, end))
            i = end
            continue
        elif text[i] in '"\'`':
            quote = text[i]
        out.append(text[i])
        i += 1
    return ''.join(out)


def js_sites(text: str) -> Counter:
    text = without_comments(text)
    out = Counter()
    for what, pattern in JS_REFERENCES:
        if n := len(pattern.findall(text)):
            out[what] += n
    seen = set()
    for pattern in (JS_FROM, JS_LOAD):
        for m in pattern.finditer(text):
            name = m.group('module')
            if m.start('module') in seen:
                continue
            seen.add(m.start('module'))
            if JS_PACKAGES.match(name):
                out[f'import {name}'] += 1
            elif name in ('crypto', 'node:crypto'):
                names = m.group('names')
                if '{' not in names or set(re.findall(r'[A-Za-z_$*][\w$]*', names)) - JS_HARMLESS:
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
            except (SyntaxError, ValueError) as e:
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


def parse_baseline(text: str) -> tuple[list[str], Sites, dict]:
    """The comment lines, the counts, and the reasons."""
    comments, sites, reasons = [], Counter(), {}
    for line in text.splitlines():
        if line.startswith('#') or not line.strip():
            comments.append(line)
            continue
        entry, _, reason = line.partition('  # ')
        count, path, what = entry.rstrip().split(' ', 2)
        if (path, what) in sites or int(count) < 1:
            sys.exit(f'check-signature-sites: {BASELINE}: {line!r} is listed twice, or counts nothing')
        sites[(path, what)] = int(count)
        if reason.strip():
            reasons[(path, what)] = reason.strip()
    return comments, sites, reasons


def against_base(root: Path, ref: str) -> int:
    """A line that is new or higher than in `ref` carries a reason, written for this change."""
    if subprocess.run(['git', 'rev-parse', '-q', '--verify', f'{ref}^{{commit}}'], cwd=root, capture_output=True).returncode:
        print(f'check-signature-sites: {ref} is not a commit here; nothing was compared')
        return 1
    # From where this branch left it: a line `ref` lowered since is not one this change raised.
    fork = subprocess.run(['git', 'merge-base', ref, 'HEAD'], cwd=root, capture_output=True, text=True)
    ref = fork.stdout.strip()[:12] if fork.returncode == 0 else ref
    show = subprocess.run(['git', 'show', f'{ref}:{BASELINE}'], cwd=root, capture_output=True, text=True)
    if show.returncode:
        print(f'check-signature-sites: {ref} has no {BASELINE}: this change adds it, and there is nothing to compare')
        return 0
    _, now, reasons = parse_baseline((root / BASELINE).read_text())
    _, then, old = parse_baseline(show.stdout)
    plain = lambda reason: ''.join(c for c in reason.lower() if c.isalnum())
    before = {key: plain(reason) for key, reason in old.items()}
    given = {key: plain(reason) for key, reason in reasons.items()}
    faults = []
    for key, n in sorted(now.items()):
        if n <= then[key]:
            continue
        reason, said = given.get(key), ''
        if not reason:
            said = 'has no reason'
        elif reason == before.get(key):
            said = 'keeps the reason it had for fewer'
        elif reason in before.values() or any(r == reason and k[0] != key[0] for k, r in given.items()):
            said = 'has the reason of another line'
        if said:
            faults.append(f'RAISED {key[0]}: {key[1]} from {then[key]} to {n}, and the line {said}. Sign and verify through `sig`, or end the line `  # why`')
    print('\n'.join([*faults, f'check-signature-sites: against {ref}: {len(faults)} line(s) raised without a reason']))
    return 1 if faults else 0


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
    comments, listed, reasons = parse_baseline((root / BASELINE).read_text())
    found, faults = Counter(), []
    for name in halves:
        sites, more = {'rust': rust_sites, 'text': text_sites}[name](root)
        found += sites
        faults += more
    if update and not faults:
        found += Counter({k: n for k, n in listed.items() if half(k[0]) not in halves})
        lines = [f'{n} {k[0]} {k[1]}' + (f'  # {reasons[k]}' if k in reasons else '') for k, n in sorted(found.items())]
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
    if '--base' in argv:
        i = argv.index('--base')
        base, argv = argv[i + 1], argv[:i] + argv[i + 2:]
    else:
        base = None
    known = {'--rust', '--text', '--update-baseline', '--root'}
    root = ROOT
    if '--root' in argv:
        i = argv.index('--root')
        root = Path(argv[i + 1])
        argv = argv[:i] + argv[i + 2:]
    if set(argv) - known:
        print(__doc__)
        return 2
    if base is not None:
        return against_base(root, base)
    halves = [h for h in ('rust', 'text') if f'--{h}' in argv] or ['rust', 'text']
    return check(root, halves, '--update-baseline' in argv)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
