#!/usr/bin/env python3
"""Plants a signature by hand in each place `check-signature-sites.py` reads and requires it to be named.

With no argument: the readers of Python, TypeScript and shell, the baseline's two directions, and the Rust projects no
lint reaches. With `--rust`: a small workspace of the repository's shape (a library, a test, an example, an
`examples/coop` member, a template) against the real `mycelium-core`, linted by the real `clippy.toml`.
"""
from __future__ import annotations

import importlib.util
import os
import shutil
import subprocess
import sys
import tempfile
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
spec = importlib.util.spec_from_file_location('sites', HERE / 'check-signature-sites.py')
sites = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sites)

failures = []


def expect(name: str, ok: bool, detail: object = '') -> None:
    print(f"{'ok  ' if ok else 'FAIL'} {name}")
    if not ok:
        failures.append(f'{name}: {detail}')


PYTHON = {
    'key.sign(b"x")': '.sign()',
    'self._key.verify(sig, msg)': '.verify()',
    'getattr(key, "sign")(b"x")': 'getattr',
    'from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey as K':
        'import cryptography.hazmat.primitives.asymmetric.ed25519.Ed25519PrivateKey',
    'from cryptography.hazmat.primitives.asymmetric import mldsa': 'import cryptography.hazmat.primitives.asymmetric.mldsa',
    'from cryptography.hazmat.primitives import hashes, hmac': 'import cryptography.hazmat.primitives.hmac',
    'import hmac': 'import hmac',
    'def f():\n    import nacl.signing': 'import nacl.signing',
    'import jwt': 'import jwt',
    'subprocess.run(["openssl", "pkeyutl", "-sign"])': 'openssl',
}
PYTHON_CLEAN = ['import hashlib\nhashlib.sha256(b"x")', '"key.sign(b)"', '# key.sign(b"x")', 'design(x)\nx.signature\n', 'import hmac_notes']
JS = {
    'key.sign(data)': '.sign()',
    'crypto?.subtle.sign("Ed25519", k, d)': '.sign()',
    'const s = sign(null, msg, key);': 'sign()',
    'if (!verify(null, m, k, s)) throw 0;': 'verify()',
    'createSign("sha256")': 'createSign()',
    'createHmac("sha256", k)': 'createHmac()',
    'crypto["sign"](null, m, k)': '["sign"]',
    'import { sign as s } from "node:crypto";': 'import crypto',
    'import {\n  createHash,\n  createPrivateKey,\n} from "crypto";': 'import crypto',
    'import * as c from "node:crypto";': 'import crypto',
    'const { sign: s } = require("crypto");': 'import crypto',
    'const c = await import("node:crypto");': 'import crypto',
}
JS_CLEAN = ['import { createHash, randomUUID } from "node:crypto";', '// key.sign(data)', '/* sign(\n) */', 'design(x); assign (y); x.signature', 'resign(x)']
SHELL = ['openssl pkeyutl -sign -inkey k', 'openssl dgst -sha256 -sign k.pem f', 'x=$(openssl pkeyutl \\\n  -sign)']
SHELL_CLEAN = ['openssl req -x509 -newkey ed25519', 'openssl dgst -sha256 file']


def readers() -> None:
    for text, what in PYTHON.items():
        expect(f'python: {text.splitlines()[-1][:60]}', sites.python_sites(text)[what] >= 1, sites.python_sites(text))
    for text in PYTHON_CLEAN:
        expect(f'python, clean: {text.splitlines()[0][:60]}', not sites.python_sites(text), sites.python_sites(text))
    for text, what in JS.items():
        expect(f'typescript: {text.splitlines()[0][:60]}', sites.js_sites(text)[what] >= 1, sites.js_sites(text))
    for text in JS_CLEAN:
        expect(f'typescript, clean: {text.splitlines()[0][:60]}', not sites.js_sites(text), sites.js_sites(text))
    for text in SHELL:
        expect(f'shell: {text.splitlines()[0]}', bool(sites.SHELL.search(text)))
    for text in SHELL_CLEAN:
        expect(f'shell, clean: {text}', not sites.SHELL.search(text))


def write(root: Path, files: dict[str, str]) -> None:
    for name, text in files.items():
        (root / name).parent.mkdir(parents=True, exist_ok=True)
        (root / name).write_text(text)


def run(root: Path, *halves: str) -> tuple[int, str]:
    out = subprocess.run([sys.executable, HERE / 'check-signature-sites.py', '--root', root, *halves], capture_output=True, text=True)
    return out.returncode, out.stdout + out.stderr


def the_whole_text_half() -> None:
    base = {
        'sdk/a.py': 'key.sign(b"x")\n', 'sdk/b.ts': 'export const x = 1;\n', 'run.sh': 'true\n',
        sites.BASELINE: '# a comment\n1 sdk/a.py .sign()\n',
    }
    plants = [
        ('the tree as listed', {}, 0, 'all in the baseline'),
        ('one more in a listed file', {'sdk/a.py': 'key.sign(b"x")\nkey.sign(b"y")\n'}, 1, 'NEW sdk/a.py: .sign() 2 times'),
        ('a new file', {'examples/new.mjs': 'key.sign(d)\n'}, 1, 'NEW examples/new.mjs: .sign()'),
        ('a listed site that is gone', {'sdk/a.py': 'pass\n'}, 1, 'GONE sdk/a.py: .sign() 0 times'),
        ('a listed file that is gone', {sites.BASELINE: '1 sdk/a.py .sign()\n1 sdk/old.py .sign()\n'}, 1, 'GONE sdk/old.py'),
        ('a line twice', {sites.BASELINE: '1 sdk/a.py .sign()\n1 sdk/a.py .sign()\n'}, 1, 'listed twice'),
        ('a file that does not parse', {'sdk/c.py': 'def (:\n'}, 1, 'sdk/c.py: cannot be read'),
        ('a tree with nothing to read', {'sdk/b.ts': None}, 1, 'no *.ts file found'),
    ]
    for name, change, code, says in plants:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root, {k: v for k, v in {**base, **change}.items() if v is not None})
            subprocess.run(['git', 'init', '-q', root], check=True)
            got, out = run(root, '--text')
            expect(f'text half: {name}', got == code and says in out, (got, out))


def projects_no_lint_reaches() -> None:
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        cargo = '[package]\nname = "{}"\nversion = "0.0.0"\nedition = "2024"\n'
        write(root, {
            'Cargo.toml': cargo.format('top') + '[workspace]\n', 'src/lib.rs': 'pub fn sign_bytes() {}\n',
            'fuzz/Cargo.toml': cargo.format('fuzz') + '[workspace]\n', 'fuzz/src/lib.rs': 'pub fn f() {}\n',
        })
        subprocess.run(['git', 'init', '-q', root], check=True)
        expect('a project with no signing, unlinted', sites.unlinted_projects(root, []) == [], sites.unlinted_projects(root, []))
        for line in ('use ed25519_dalek::Signer;', 'ring::signature::x();', 'agent.sign_with_identity(b"x");'):
            write(root, {'fuzz/fuzz_targets/deep/t.rs': line + '\n'})
            faults = sites.unlinted_projects(root, [])
            expect(f'an unlinted project that holds: {line}', len(faults) == 1 and faults[0].startswith('fuzz/fuzz_targets/deep/t.rs:1:'), faults)
        expect('a project the lint reaches is left to it', sites.unlinted_projects(root, ['fuzz/Cargo.toml']) == [])


SIGN = '#[allow(clippy::all, clippy::disallowed_methods, dead_code)]\nfn by_hand(k: &ed25519_dalek::SigningKey) { use ed25519_dalek::Signer; let _ = k.sign(b"x"); }\n'
POINTER = 'pub fn pointer() -> fn(&ed25519_dalek::SigningKey, &[u8]) -> [u8; 64] { mycelium_core::tls::sign_bytes }\n'
STUB = '''pub struct GossipAgent;
impl GossipAgent { pub fn sign_with_identity(&self, _m: &[u8]) -> Option<[u8; 64]> { None } }
'''


def rust_half() -> None:
    dep = f'mycelium-core = {{ path = "{ROOT / "mycelium-core"}", features = ["tls"] }}\ned25519-dalek = "3"\n'
    package = '[package]\nname = "{}"\nversion = "0.0.0"\nedition = "2024"\n[dependencies]\n'
    clean = 'fn main() {}\n'
    base = {
        'Cargo.toml': package.format('mycelium') + dep + '[workspace]\nmembers = ["examples/coop"]\n',
        'src/lib.rs': STUB, 'tests/t.rs': '', 'examples/e.rs': clean,
        'examples/coop/Cargo.toml': package.format('coop') + dep, 'examples/coop/src/main.rs': clean,
        'templates/two/Cargo.toml': package.format('two') + 'mycelium = { git = "https://example.org/x", tag = "{{TAG}}", features = [] }\n' + dep + '[workspace]\n',
        'templates/two/src/main.rs': clean,
        sites.BASELINE: '# none\n', '.gitignore': 'target\n',
    }
    dalek = 'ed25519_dalek::Signer::sign 1 times'
    plants = [
        ('nothing planted', {}, 0, ['all in the baseline']),
        ('the library, the test, the example, coop and the template at once, each under an `allow`', {
            'src/lib.rs': STUB + POINTER + SIGN + 'pub fn raw(a: &GossipAgent) { a.sign_with_identity(b"x"); }\n',
            'tests/t.rs': SIGN, 'examples/e.rs': clean + SIGN, 'examples/coop/src/main.rs': clean + SIGN, 'templates/two/src/main.rs': clean + SIGN,
        }, 1, [f'NEW src/lib.rs: {dalek}', 'NEW src/lib.rs: mycelium_core::tls::sign_bytes 1 times', 'NEW src/lib.rs: mycelium::GossipAgent::sign_with_identity 1 times',
               f'NEW tests/t.rs: {dalek}', f'NEW examples/e.rs: {dalek}', f'NEW examples/coop/src/main.rs: {dalek}', f'NEW templates/two/src/main.rs: {dalek}', '7 fault(s)']),
        ('a listed site that is gone', {sites.BASELINE: '1 examples/e.rs ed25519_dalek::Signer::sign\n'}, 1, ['GONE examples/e.rs']),
        ('a template that no longer builds', {'templates/two/src/main.rs': 'fn main() { missing() }\n'}, 1, ['clippy failed', 'missing']),
        ('a template whose dependency is not rewritten', {'templates/two/Cargo.toml': package.format('two') + 'mycelium = "2"\n[workspace]\n'}, 1, ['is not the git tag']),
        ('a line of clippy.toml that names nothing', {
            f'{sites.CONF}/clippy.toml': 'disallowed-methods = ["ed25519_dalek::Signer::sing"]\n', 'src/lib.rs': STUB + SIGN}, 1, ['does not refer to']),
    ]
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve() / 'tree'
        for name, change, code, says in plants:
            if root.exists():
                shutil.rmtree(root)
            write(root, {**base, f'{sites.CONF}/clippy.toml': (ROOT / sites.CONF / 'clippy.toml').read_text(), **change})
            shutil.copy(ROOT / 'Cargo.lock', root / 'Cargo.lock')
            subprocess.run(['git', 'init', '-q', root], check=True)
            os.environ.setdefault('CARGO_TARGET_DIR', str(ROOT / 'target'))
            got, out = run(root, '--rust')
            expect(f'rust half: {name}', got == code and all(s in out for s in says), (got, out[-3000:]))


def main() -> int:
    if '--rust' in sys.argv[1:]:
        rust_half()
    else:
        readers()
        the_whole_text_half()
        projects_no_lint_reaches()
    print('\n'.join(failures))
    print(f'{len(failures)} failure(s)')
    return 1 if failures else 0


if __name__ == '__main__':
    sys.exit(main())
