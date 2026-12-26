#!/usr/bin/env python3
"""Writes the golden vectors of the signing envelope, one file per domain, beside this script.

No Mycelium code is used: the bytes are laid out here from docs/reference/signatures.md, and signed by the OpenSSL
command line (3.5 or later, for ML-DSA). The table below is a second copy of the registry on purpose; the Rust test
`the_registry_and_the_vectors_agree` compares the two. Every signature is made deterministically (Ed25519 always is;
ECDSA with an RFC 6979 nonce; ML-DSA in its deterministic variant), so a run reproduces the files byte for byte:

    python3 tests/fixtures/sig-v3/generate.py            # write
    python3 tests/fixtures/sig-v3/generate.py --check    # compare, write nothing

CI does not run it (its OpenSSL is older); CI reads the files it wrote.
"""
from __future__ import annotations

import base64
import hashlib
import json
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ED, P256, PAIR = 1, 2, 3
NONE, FLEET, ORIGIN = 0, 1, 2

DOMAINS = [
    ('ca/key-endorsement', PAIR, FLEET), ('ca/succession', PAIR, FLEET), ('identity/revocation', PAIR, FLEET),
    ('membership/removal', PAIR, FLEET), ('identity/role', ED, FLEET), ('audit/record', ED, FLEET),
    ('audit/checkpoint', PAIR, FLEET), ('capability/policy', PAIR, FLEET), ('consensus/message', ED, FLEET),
    ('call/envelope', ED, FLEET), ('call/exchanged-token', ED, FLEET), ('call/client', ED, FLEET),
    ('call/window', ED, FLEET), ('grant/decision-service', ED, FLEET), ('grant/decision-consent', P256, FLEET),
    ('grant/use', ED, FLEET), ('mandate/grant', ED, FLEET), ('mandate/possession', ED, FLEET),
    ('mandate/checkpoint', ED, FLEET), ('federation/call', ED, NONE), ('federation/catalogue', ED, NONE),
    ('federation/descriptor', ED, NONE), ('knowledge/member-record', ED, FLEET), ('knowledge/member-head', ED, FLEET),
    ('knowledge/external-record', ED, NONE), ('knowledge/external-head', ED, NONE), ('knowledge/cohort', ED, FLEET),
    ('rights/head', ED, FLEET), ('facts/document', ED, ORIGIN), ('facts/field', ED, ORIGIN),
    ('commitment/offer', ED, FLEET), ('commitment/close', ED, FLEET), ('commitment/award', ED, FLEET),
    ('commitment/assessment', ED, FLEET), ('catalogue/entry', PAIR, NONE), ('catalogue/acceptance', PAIR, NONE),
    ('app/example.note-1', ED, FLEET),
]

# Test keys, for these files only.
ED_SEED = bytes(range(1, 33))
ML_DSA_SEED = bytes(range(101, 133))
P256_SCALAR = bytes(range(33, 65))
FLEET_ID = hashlib.sha256(b'the fleet of the vectors').digest()
OTHER_FLEET_ID = hashlib.sha256(b'another fleet').digest()


def der(tag: int, body: bytes) -> bytes:
    n = len(body)
    length = bytes([n]) if n < 128 else bytes([0x80 | (n.bit_length() + 7) // 8]) + n.to_bytes((n.bit_length() + 7) // 8, 'big')
    return bytes([tag]) + length + body


def pkcs8(algorithm: bytes, private: bytes) -> bytes:
    return der(0x30, der(0x02, b'\0') + der(0x30, algorithm) + der(0x04, private))


OID_ED25519 = der(0x06, bytes.fromhex('2b6570'))
OID_ML_DSA_65 = der(0x06, bytes.fromhex('608648016503040312'))
OID_EC = der(0x06, bytes.fromhex('2a8648ce3d0201')) + der(0x06, bytes.fromhex('2a8648ce3d030107'))
KEYS = {
    'ed25519': pkcs8(OID_ED25519, der(0x04, ED_SEED)),
    'ml-dsa-65': pkcs8(OID_ML_DSA_65, der(0x80, ML_DSA_SEED)),
    'p256': pkcs8(OID_EC, der(0x30, der(0x02, b'\1') + der(0x04, P256_SCALAR))),
}
SIGN_OPTIONS = {
    'ed25519': [], 'ml-dsa-65': ['-pkeyopt', 'deterministic:1'], 'p256': ['-digest', 'sha256', '-pkeyopt', 'nonce-type:1'],
}
RAW_KEY_LENGTH = {'ed25519': 32, 'ml-dsa-65': 1952, 'p256': 65}


class Signer:
    def __init__(self, tmp: Path):
        self.tmp = tmp
        for name, key in KEYS.items():
            (tmp / name).write_bytes(key)

    def public(self, name: str) -> bytes:
        spki = subprocess.check_output(['openssl', 'pkey', '-inform', 'DER', '-in', self.tmp / name, '-pubout', '-outform', 'DER'])
        return spki[-RAW_KEY_LENGTH[name]:]

    def sign(self, name: str, message: bytes) -> bytes:
        (self.tmp / 'message').write_bytes(message)
        return subprocess.check_output(['openssl', 'pkeyutl', '-sign', '-rawin', '-keyform', 'DER', '-inkey', self.tmp / name,
                                        '-in', self.tmp / 'message', *SIGN_OPTIONS[name]])


HALVES = {ED: ['ed25519'], P256: ['p256'], PAIR: ['ed25519', 'ml-dsa-65']}


def lay_out(suite: int, domain: str, scope: int, scope_id: bytes, key_id: bytes, payload: bytes) -> bytes:
    name = domain.encode('ascii')
    return (b'mycelium/sig/v3\0' + bytes([suite, len(name)]) + name + bytes([scope]) + scope_id + key_id
            + struct.pack('<Q', len(payload)) + payload)


def flipped(carried: bytes, at: int) -> dict:
    """The carried signature with the lowest bit of byte `at` changed, as pieces."""
    return {'carried': [{'at': 0, 'len': at}, {'hex': bytes([carried[at] ^ 1]).hex()}, {'at': at + 1, 'len': len(carried) - at - 1}]}


def cases(suite: int, scope: int, domain: str, carried: bytes) -> list[dict]:
    """Changes to the first vector, each refused by the name given. `carried` is a list of pieces: `at`/`len` of the
    first vector's signature, of the second's where `of` is 1, or literal `hex`."""
    n = len(carried)
    other = next(d for d, s, k in DOMAINS if s == suite and k == scope and d != domain) if suite != P256 else 'app/other'
    out = [
        {'name': 'another domain', 'domain': other, 'expect': 'signature'},
        {'name': 'another payload', 'payload_hex': 'ff', 'expect': 'signature'},
        {'name': 'an unknown suite byte', 'carried': [{'hex': '00'}, {'at': 1, 'len': n - 1}], 'expect': 'suite_unknown'},
        {'name': "another suite's byte", 'carried': [{'hex': bytes([suite % 3 + 1]).hex()}, {'at': 1, 'len': n - 1}], 'expect': 'suite_unexpected'},
        {'name': 'a changed hint', **flipped(carried, 8), 'expect': 'key_hint'},
        {'name': 'cut to its header', 'carried': [{'at': 0, 'len': 9}], 'expect': 'signature_length'},
    ]
    if scope != NONE:
        out.append({'name': 'another fleet', 'scope_id_hex': OTHER_FLEET_ID.hex(), 'expect': 'signature'})
    if suite == ED:
        out += [
            {'name': 'one bit of R', **flipped(carried, 9), 'expect': 'signature'},
            {'name': 'one bit of S', **flipped(carried, n - 32), 'expect': 'signature'},
            {'name': 'a byte appended', 'carried': [{'at': 0, 'len': n}, {'hex': '00'}], 'expect': 'signature_length'},
        ]
    if suite == P256:
        out.append({'name': 'one bit of s', **flipped(carried, n - 1), 'expect': 'signature'})
    if suite == PAIR:
        head, ed, ml = {'at': 0, 'len': 9}, {'at': 9, 'len': 64}, {'at': 73, 'len': 3309}
        out += [
            {'name': 'the Ed25519 half alone', 'carried': [head, ed], 'expect': 'pair_half_missing'},
            {'name': 'the ML-DSA half alone', 'carried': [head, ml], 'expect': 'pair_half_missing'},
            {'name': 'the Ed25519 half twice', 'carried': [head, ed, ed], 'expect': 'pair_half_repeated'},
            {'name': 'the ML-DSA half twice', 'carried': [head, ml, ml], 'expect': 'pair_half_repeated'},
            {'name': 'the halves swapped', 'carried': [head, ml, ed], 'expect': 'pair_halves_swapped'},
            {'name': "another record's Ed25519 half", 'carried': [head, {**ed, 'of': 1}, ml], 'expect': 'pair_ed25519_half'},
            {'name': "another record's ML-DSA half", 'carried': [head, ed, {**ml, 'of': 1}], 'expect': 'pair_ml_dsa_half'},
            {'name': 'one bit of the Ed25519 half', **flipped(carried, 9), 'expect': 'pair_ed25519_half'},
            {'name': 'one bit of the ML-DSA half', **flipped(carried, n - 1000), 'expect': 'pair_ml_dsa_half'},
        ]
    return out


def vector_file(signer: Signer, domain: str, suite: int, scope: int) -> dict:
    public = b''.join(signer.public(h) for h in HALVES[suite])
    key_id = hashlib.sha256(b'mycelium/key/v3\0' + bytes([suite]) + public).digest()
    scope_id = FLEET_ID if scope != NONE else bytes(32)
    vectors = []
    for payload in (b'a payload of ' + domain.encode() + b'\0\xff\r\n', b''):
        signed = lay_out(suite, domain, scope, scope_id, key_id, payload)
        carried = bytes([suite]) + key_id[:8] + b''.join(signer.sign(h, signed) for h in HALVES[suite])
        vectors.append({'payload_hex': payload.hex(), 'signed_bytes_hex': signed.hex(), 'signature': base64.b64encode(carried).decode()})
    return {
        'domain': domain, 'suite': suite, 'scope_kind': scope, 'scope_id_hex': scope_id.hex(),
        'secret_hex': {h: {'ed25519': ED_SEED, 'ml-dsa-65': ML_DSA_SEED, 'p256': P256_SCALAR}[h].hex() for h in HALVES[suite]},
        'public_key': base64.b64encode(public).decode(), 'key_id_hex': key_id.hex(),
        'vectors': vectors, 'cases': cases(suite, scope, domain, base64.b64decode(vectors[0]['signature'])),
    }


def main() -> int:
    check = sys.argv[1:] == ['--check']
    if sys.argv[1:] and not check:
        print(__doc__)
        return 2
    want = {}
    with tempfile.TemporaryDirectory() as tmp:
        signer = Signer(Path(tmp))
        for domain, suite, scope in DOMAINS:
            text = json.dumps(vector_file(signer, domain, suite, scope), indent=1) + '\n'
            want[domain.replace('/', '__') + '.json'] = text
    if not check:
        for name, text in want.items():
            (HERE / name).write_text(text)
        print(f'{len(want)} files written')
        return 0
    have = {p.name: p.read_text() for p in HERE.glob('*.json')}
    wrong = sorted(n for n in want.keys() | have.keys() if want.get(n) != have.get(n))
    print('\n'.join(f'differs: {n}' for n in wrong) or f'{len(want)} files reproduced')
    return 1 if wrong else 0


if __name__ == '__main__':
    sys.exit(main())
