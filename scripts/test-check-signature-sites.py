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
    'key.sign(b"x")': '.sign',
    'self._key.verify(sig, msg)': '.verify',
    'f = key.sign\nf(b"x")': '.sign',
    'list(map(key.sign, messages))': '.sign',
    'key.sign_digest(d)': '.sign_digest',
    'getattr(key, "sign")(b"x")': 'getattr',
    'operator.methodcaller("sign", b"x")(key)': 'getattr',
    'from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey as K':
        'import cryptography.hazmat.primitives.asymmetric.ed25519.Ed25519PrivateKey',
    'from cryptography.hazmat.primitives.asymmetric.ed25519 import *': 'import cryptography.hazmat.primitives.asymmetric.ed25519.*',
    'from cryptography.hazmat import primitives': 'import cryptography.hazmat.primitives',
    'import cryptography.hazmat.primitives as p': 'import cryptography.hazmat.primitives',
    'from cryptography.hazmat.primitives.serialization import load_pem_private_key': 'import cryptography.hazmat.primitives.serialization.load_pem_private_key',
    'from cryptography.hazmat.primitives import hashes, hmac': 'import cryptography.hazmat.primitives.hmac',
    'm = importlib.import_module("cryptography.hazmat.primitives.asymmetric.ed25519")': 'import cryptography.hazmat.primitives.asymmetric.ed25519',
    'm = __import__("nacl.signing")': 'import nacl.signing',
    'import pysodium': 'import pysodium',
    'import hmac': 'import hmac',
    'def f():\n    import nacl.signing': 'import nacl.signing',
    'import jwt': 'import jwt',
    'subprocess.run(["openssl", "pkeyutl", "-sign"])': 'openssl',
    'subprocess.run([OPENSSL, "dgst", "-sign", k])': 'openssl',
    'subprocess.run("openssl pkeyutl -sign -inkey k", shell=True)': 'openssl',
}
PYTHON_CLEAN = ['import hashlib\nhashlib.sha256(b"x")', '"key.sign(b)"', '# key.sign(b"x")', 'design(x)\nx.signature\nx.signed\n', 'import hmac_notes',
                'from cryptography.hazmat.primitives import hashes', 'from cryptography.exceptions import InvalidSignature', '["openssl", "dgst", "-sha256"]']
JS = {
    'key.sign(data)': '.sign',
    'const f = key.sign; f(data);': '.sign',
    'crypto?.subtle.sign("Ed25519", k, d)': '.sign',
    'nacl.sign.detached(m, k)': '.sign',
    'await ed.signAsync(m, k)': '.sign',
    'ed.verifyAsync(s, m, k)': '.verify',
    'const u = "a //b"; key.sign(m)': '.sign',
    'const u = `\n//` + key.sign(m)': '.sign',
    'const s = sign(null, msg, key);': 'sign()',
    'await signAsync(m, k)': 'sign()',
    'if (!verify(null, m, k, s)) throw 0;': 'verify()',
    'createSign("sha256")': 'createSign()',
    'const h = c.createHmac;': 'createHmac()',
    'crypto["sign"](null, m, k)': '"sign"',
    'Reflect.get(c, "verify")(null, m, k, s)': '"sign"',
    'import { sign as s } from "node:crypto";': 'import crypto',
    'import {\n  createHash,\n  createPrivateKey,\n} from "crypto";': 'import crypto',
    'import * as c from "node:crypto";': 'import crypto',
    'import c from "node:crypto";': 'import crypto',
    'import c = require("node:crypto");': 'import crypto',
    'export { sign as s } from "node:crypto";': 'import crypto',
    'export * from "crypto";': 'import crypto',
    'const { sign: s } = require("crypto");': 'import crypto',
    'const c = await import("node:crypto");': 'import crypto',
    'process.getBuiltinModule("node:crypto")': 'import crypto',
    'import { getPublicKey } from "@noble/ed25519";': 'import @noble/ed25519',
    'const n = require("tweetnacl");': 'import tweetnacl',
    'const j = await import("jose");': 'import jose',
    'export * from "jsonwebtoken";': 'import jsonwebtoken',
}
JS_CLEAN = ['import { createHash, randomUUID } from "node:crypto";', 'const { createHash } = require("crypto");', '// key.sign(data)', '/* sign(\n) */',
            'design(x); assign (y); x.signature; x.signed', 'resign(x)', 'import { x } from "./sign_page";']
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
        sites.BASELINE: '# a comment\n1 sdk/a.py .sign\n',
    }
    plants = [
        ('the tree as listed', {}, 0, 'all in the baseline'),
        ('one more in a listed file', {'sdk/a.py': 'key.sign(b"x")\nkey.sign(b"y")\n'}, 1, 'NEW sdk/a.py: .sign 2 times'),
        ('a new file', {'examples/new.mjs': 'key.sign(d)\n'}, 1, 'NEW examples/new.mjs: .sign'),
        ('a listed site that is gone', {'sdk/a.py': 'pass\n'}, 1, 'GONE sdk/a.py: .sign 0 times'),
        ('a listed file that is gone', {sites.BASELINE: '1 sdk/a.py .sign\n1 sdk/old.py .sign\n'}, 1, 'GONE sdk/old.py'),
        ('a line twice', {sites.BASELINE: '1 sdk/a.py .sign\n1 sdk/a.py .sign\n'}, 1, 'listed twice'),
        ('a file that does not parse', {'sdk/c.py': 'def (:\n'}, 1, 'sdk/c.py: cannot be read'),
        ('TypeScript whose comment never ends', {'sdk/b.ts': 'const r = /[/*]/;\nkey.sign(d);\n'}, 1, 'sdk/b.ts: cannot be read'),
        ('a tree with nothing to read', {'sdk/b.ts': None}, 1, 'no *.ts file found'),
    ]
    for name, change, code, says in plants:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root, {k: v for k, v in {**base, **change}.items() if v is not None})
            subprocess.run(['git', 'init', '-q', root], check=True)
            got, out = run(root, '--text')
            expect(f'text half: {name}', got == code and says in out, (got, out))


def the_baseline_against_another() -> None:
    def git(root: Path, *args: str) -> None:
        subprocess.run(['git', '-c', 'user.name=t', '-c', 'user.email=t@example.org', '-c', 'commit.gpgsign=false', *args], cwd=root, check=True, capture_output=True)

    before = '1 a.py .sign\n2 b.py .sign  # why two\n'
    changes = [
        ('unchanged', before, 0, '0 line(s) raised'),
        ('one lowered and one gone', '1 b.py .sign  # why two\n', 0, '0 line(s) raised'),
        ('a new line without a reason', before + '1 c.py .sign\n', 1, 'RAISED c.py: .sign from 0 to 1, and the line has no reason'),
        ('a new line with one', before + '1 c.py .sign  # a vector test\n', 0, '0 line(s) raised'),
        ('an empty reason', before + '1 c.py .sign  #  \n', 1, 'RAISED c.py'),
        ('a raised count without a reason', before.replace('1 a.py', '2 a.py'), 1, 'RAISED a.py: .sign from 1 to 2'),
        ('a raised count under its old reason', before.replace('2 b.py', '3 b.py'), 1, 'keeps the reason it had for fewer'),
        ('a raised count under its old reason, respelt', '1 a.py .sign\n3 b.py .sign  # Why, two.\n', 1, 'keeps the reason it had for fewer'),
        ('a reason of punctuation', before + '1 c.py .sign  # --\n', 1, 'RAISED c.py: .sign from 0 to 1, and the line has no reason'),
        ("another line's reason, respelt", before + '1 c.py .sign  # WHY TWO!\n', 1, 'RAISED c.py: .sign from 0 to 1, and the line has the reason of another line'),
        ('two files, one reason', before + '1 c.py .sign  # new\n1 d.py .sign  # New.\n', 1, '2 line(s) raised'),
        ('one file, one reason', before + '1 c.py .sign  # new\n1 c.py .verify  # new\n', 0, '0 line(s) raised'),
        ('a raised count under a new reason', '1 a.py .sign\n3 b.py .sign  # why three\n', 0, '0 line(s) raised'),
    ]
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        write(root, {'x': ''})
        git(root, 'init', '-q')
        git(root, 'add', '.')
        git(root, 'commit', '-q', '-m', 'none')
        write(root, {sites.BASELINE: before})
        got, out = run(root, '--base', 'HEAD')
        expect('against a base without a baseline', got == 0 and 'nothing to compare' in out, (got, out))
        git(root, 'add', '.')
        git(root, 'commit', '-q', '-m', 'one')
        for name, text, code, says in changes:
            write(root, {sites.BASELINE: text})
            got, out = run(root, '--base', 'HEAD')
            expect(f'against the base: {name}', got == code and says in out, (got, out))
        # The base lowers a line after this branch left it: the branch, which still has the old count, raised nothing.
        branch = subprocess.check_output(['git', 'branch', '--show-current'], cwd=root, text=True).strip()
        git(root, 'checkout', '-q', '-f', '-b', 'base')
        write(root, {sites.BASELINE: '1 b.py .sign  # why two\n'})
        git(root, 'commit', '-q', '-a', '-m', 'lowered')
        git(root, 'checkout', '-q', branch)
        got, out = run(root, '--base', 'base')
        expect('against a base that lowered a line since the fork', got == 0 and '0 line(s) raised' in out, (got, out))
        got, out = run(root, '--base', 'no-such-ref')
        expect('against a base that is not there', got == 1 and 'nothing was compared' in out, (got, out))
        write(root, {sites.BASELINE: '# head\n9 a.py .sign  # why\n', 'a.py': 'key.sign\n', 'b.ts': '1\n', 'c.sh': 'true\n'})
        run(root, '--text', '--update-baseline')
        text = (root / sites.BASELINE).read_text()
        expect('an update keeps comments and reasons', text == '# head\n1 a.py .sign  # why\n', text)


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


# One function a line, and the name the lint gives what it holds. Each is a door beside the obvious one.
DOORS = {
    'fn a(k: &SigningKey) { use sig::MultipartSigner; let _: Signature = k.multipart_sign(&[b"x"]); }': 'MultipartSigner::multipart_sign',
    'fn b(k: &VerifyingKey, s: &Signature) { use sig::MultipartVerifier; let _ = k.multipart_verify(&[b"x"], s); }': 'MultipartVerifier::multipart_verify',
    'async fn c(k: &SigningKey) { use sig::AsyncSigner; let _: Result<Signature, _> = k.sign_async(b"x").await; }': 'AsyncSigner::sign_async',
    'fn d(k: &aws::EcdsaKeyPair, d: &Digest) { let _ = k.sign_digest(d); }': 'aws_lc_rs::signature::EcdsaKeyPair::sign_digest',
    'fn e(k: &aws::RsaKeyPair, d: &Digest) { let _ = k.sign_digest(&aws::RSA_PKCS1_SHA256, d, &mut []); }': 'aws_lc_rs::signature::RsaKeyPair::sign_digest',
    'fn f(k: &aws::UnparsedPublicKey<Vec<u8>>, d: &Digest) { let _ = k.verify_digest(d, b"s"); }': 'aws_lc_rs::signature::UnparsedPublicKey::verify_digest',
    'fn g(k: &aws::ParsedPublicKey, d: &Digest) { let _ = k.verify_digest_sig(d, b"s"); }': 'aws_lc_rs::signature::ParsedPublicKey::verify_digest_sig',
    'fn h() { use aws::VerificationAlgorithm; let _ = aws::ED25519.verify_sig(b"k", b"m", b"s"); }': 'aws_lc_rs::signature::VerificationAlgorithm::verify_sig',
    'fn i() { use ring::signature::VerificationAlgorithm; let _ = ring::signature::ED25519.verify(b"k"[..].into(), b"m"[..].into(), b"s"[..].into()); }': 'ring::signature::VerificationAlgorithm::verify',
    'fn j(k: &ring::hmac::Key) { let _ = ring::hmac::Context::with_key(k).sign(); }': 'ring::hmac::Context::sign',
    'fn k(k: &aws_lc_rs::hmac::Key) { let _ = aws_lc_rs::hmac::Context::with_key(k).sign(); }': 'aws_lc_rs::hmac::Context::sign',
    'fn l(k: &jsonwebtoken::EncodingKey) { let _ = jsonwebtoken::crypto::sign(b"x", k, jsonwebtoken::Algorithm::EdDSA); }': 'jsonwebtoken::crypto::sign',
    'fn m(k: &dyn rustls::sign::Signer) { let _ = k.sign(b"x"); }': 'rustls::sign::Signer::sign',
    'fn n(k: &webpki::EndEntityCert) { let _ = k.verify_signature(webpki::aws_lc_rs::ED25519, b"m", b"s"); }': 'webpki::EndEntityCert::verify_signature',
    'fn o(k: &mycelium_core::sig::SecretKey) { let _ = mycelium_core::sig::forge::raw(k, b"x"); }': 'mycelium_core::sig::forge::raw',
    'fn q(k: &rcgen::KeyPair) { use rcgen::SigningKey as _; let _ = k.sign(b"x"); }': 'rcgen::SigningKey::sign',
    'fn r(k: &mycelium_core::sig::SecretKey, f: &mycelium_core::sig::forge::Forged) { let _ = f.sign(k); }': 'mycelium_core::sig::forge::Forged::sign',
    'fn p<T: ed25519_dalek::Signer<Signature>>(k: &T) { let _ = k.sign(b"x"); }': 'ed25519_dalek::Signer::sign',
}
DOORS_HEAD = '''#![allow(clippy::all, clippy::disallowed_methods, dead_code, deprecated)]
use aws_lc_rs::{digest::Digest, signature as aws};
use ed25519_dalek::{ed25519::signature as sig, Signature, SigningKey, VerifyingKey};
'''


def rust_half() -> None:
    dep = f'''mycelium-core = {{ path = "{ROOT / "mycelium-core"}", features = ["tls", "test-support"] }}
ed25519-dalek = "3"
aws-lc-rs = {{ version = "1.18.1", default-features = false }}
ring = "0.17"
jsonwebtoken = "9"
rcgen = "0.14.12"
rustls = {{ version = "0.23", default-features = false, features = ["aws_lc_rs"] }}
webpki = {{ package = "rustls-webpki", version = "0.103", features = ["aws-lc-rs"] }}
'''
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
        ('every other door a key library has', {'tests/doors.rs': DOORS_HEAD + '\n'.join(DOORS) + '\n'}, 1,
         [*(f'{what} 1 times' for what in DOORS.values()), f'{len(DOORS)} fault(s)']),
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
        the_baseline_against_another()
        projects_no_lint_reaches()
    print('\n'.join(failures))
    print(f'{len(failures)} failure(s)')
    return 1 if failures else 0


if __name__ == '__main__':
    sys.exit(main())
