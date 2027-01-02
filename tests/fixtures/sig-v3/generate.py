#!/usr/bin/env python3
"""Writes the golden vectors of the signing envelope, one file per domain, beside this script.

No Mycelium code is used: the bytes are laid out here from docs/reference/signatures.md, and signed by the OpenSSL
command line (3.5 or later, for ML-DSA). The table below is a second copy of the registry on purpose; the Rust test
`the_registry_and_the_vectors_agree` compares the two. Every signature is made deterministically (Ed25519 always is;
ECDSA with an RFC 6979 nonce; ML-DSA in its deterministic variant), so a run reproduces the files byte for byte:

    python3 tests/fixtures/sig-v3/generate.py            # write
    python3 tests/fixtures/sig-v3/generate.py --check    # compare, write nothing

It also writes `../agentfacts/vector.json`: AgentFacts records as a node serves and stores them, with their RFC 8785 payloads
written out by hand below.

`refused-keys/ed25519.json` holds public keys a reader refuses. OpenSSL makes neither those nor the two Ed25519 signatures
below that a lax verifier accepts, so the few lines of curve arithmetic they need are here.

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
    ('ca/key-endorsement', PAIR, FLEET), ('ca/key-revocation', PAIR, FLEET), ('ca/succession', PAIR, FLEET),
    ('identity/revocation', PAIR, FLEET), ('membership/removal', PAIR, FLEET), ('identity/role', ED, FLEET), ('identity/process', ED, FLEET), ('call/busy', ED, FLEET), ('audit/record', ED, FLEET),
    ('audit/checkpoint', PAIR, FLEET), ('capability/policy', PAIR, FLEET), ('consensus/message', ED, FLEET),
    ('call/envelope', ED, FLEET), ('call/client', ED, FLEET),
    ('call/window', ED, FLEET), ('grant/request', ED, FLEET), ('grant/decision-service', ED, FLEET), ('grant/decision-consent', P256, FLEET),
    ('grant/use', ED, FLEET), ('grant/refusal', ED, FLEET), ('mandate/grant', ED, FLEET), ('mandate/possession', ED, FLEET),
    ('mandate/checkpoint', ED, FLEET), ('federation/call', ED, NONE), ('federation/catalogue', ED, NONE),
    ('federation/descriptor', ED, NONE), ('knowledge/member-record', ED, FLEET), ('knowledge/member-head', ED, FLEET),
    ('knowledge/external-record', ED, NONE), ('knowledge/external-head', ED, NONE), ('knowledge/cohort', ED, FLEET),
    ('rights/head', ED, FLEET), ('facts/document', ED, ORIGIN), ('facts/field', ED, ORIGIN),
    ('commitment/announcement', ED, FLEET), ('commitment/offer', ED, FLEET), ('commitment/close', ED, FLEET), ('commitment/award', ED, FLEET),
    ('commitment/report', ED, FLEET), ('commitment/assessment', ED, FLEET), ('catalogue/entry', PAIR, NONE), ('catalogue/acceptance', PAIR, NONE),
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
    'ed25519-other': pkcs8(OID_ED25519, der(0x04, b'\x66' * 32)),  # somebody else's, for AgentFacts
    'ml-dsa-65': pkcs8(OID_ML_DSA_65, der(0x80, ML_DSA_SEED)),
    'p256': pkcs8(OID_EC, der(0x30, der(0x02, b'\1') + der(0x04, P256_SCALAR))),
}
SIGN_OPTIONS = {
    'ed25519': [], 'ed25519-other': [], 'ml-dsa-65': ['-pkeyopt', 'deterministic:1'], 'p256': ['-digest', 'sha256', '-pkeyopt', 'nonce-type:1'],
}
RAW_KEY_LENGTH = {'ed25519': 32, 'ed25519-other': 32, 'ml-dsa-65': 1952, 'p256': 65}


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


# The order of the P-256 group, and of Ed25519's prime-order subgroup.
P256_N = 0xffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551
ED_L = 2**252 + 27742317777372353535851937790883648493


def p256_with_s(signature: bytes, low: bool) -> bytes:
    """The same DER signature with `s` or `n - s`, whichever is in the half asked for. Both verify."""
    n = signature[3]
    r, s = int.from_bytes(signature[4:4 + n], 'big'), int.from_bytes(signature[6 + n:], 'big')
    s = min(s, P256_N - s) if low else max(s, P256_N - s)
    return der(0x30, b''.join(der(0x02, x.to_bytes(x.bit_length() // 8 + 1, 'big')) for x in (r, s)))


def s_plus_l(signature: bytes) -> bytes:
    """The same Ed25519 signature with `S + L` for `S`."""
    return signature[:32] + (int.from_bytes(signature[32:], 'little') + ED_L).to_bytes(32, 'little')


def small_order_r(public: bytes, message: bytes) -> bytes:
    """An Ed25519 signature by the test key whose `R` is the identity: `S = k * a` satisfies `[S]B = R + [k]A`."""
    h = bytearray(hashlib.sha512(ED_SEED).digest()[:32])
    h[0] &= 248
    h[31] = h[31] & 63 | 64
    identity = (1).to_bytes(32, 'little')
    k = int.from_bytes(hashlib.sha512(identity + public + message).digest(), 'little')
    return identity + (k * int.from_bytes(h, 'little') % ED_L).to_bytes(32, 'little')


P = 2**255 - 19
D = -121665 * pow(121666, -1, P) % P
ORDER_8 = bytes.fromhex('26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc05')


def add(a: tuple[int, int], b: tuple[int, int]) -> tuple[int, int]:
    (x1, y1), (x2, y2) = a, b
    t = D * x1 * x2 * y1 * y2
    return (x1 * y2 + x2 * y1) * pow(1 + t, -1, P) % P, (y1 * y2 + x1 * x2) * pow(1 - t, -1, P) % P


def decompress(key: bytes) -> tuple[int, int]:
    n = int.from_bytes(key, 'little')
    y, sign = n & (1 << 255) - 1, n >> 255
    xx = (y * y - 1) * pow(D * y * y + 1, -1, P) % P
    x = pow(xx, (P + 3) // 8, P)
    if (x * x - xx) % P:
        x = x * pow(2, (P - 1) // 4, P) % P
    assert (x * x - xx) % P == 0
    return (P - x if x & 1 != sign else x), y


def compress(point: tuple[int, int]) -> bytes:
    return (point[1] | (point[0] & 1) << 255).to_bytes(32, 'little')


def multiply(n: int, point: tuple[int, int]) -> tuple[int, int]:
    out = (0, 1)
    while n:
        out, point, n = add(out, point) if n & 1 else out, add(point, point), n >> 1
    return out


def mixed_order_r(public: bytes, message: bytes) -> bytes:
    """An Ed25519 signature by the test key whose `R` is a sound point plus one of order 8. It satisfies the equation
    multiplied by the cofactor, `[8][S]B = [8]R + [8][k]A`, and not the one without."""
    h = bytearray(hashlib.sha512(ED_SEED).digest()[:32])
    h[0] &= 248
    h[31] = h[31] & 63 | 64
    base = decompress((4 * pow(5, -1, P) % P).to_bytes(32, 'little'))
    nonce = int.from_bytes(hashlib.sha512(b'mixed-order R' + message).digest(), 'little') % ED_L
    r = add(multiply(nonce, base), decompress(ORDER_8))
    k = int.from_bytes(hashlib.sha512(compress(r) + public + message).digest(), 'little') % ED_L
    s = (nonce + k * int.from_bytes(h, 'little')) % ED_L
    left, right = multiply(s, base), add(r, multiply(k, decompress(public)))
    assert left != right and multiply(8, left) == multiply(8, right)
    return compress(r) + s.to_bytes(32, 'little')


def refused_keys(public: bytes) -> dict:
    """Ed25519 public keys refused when they are read: every encoding of a small-order point, the other points written
    with a y at or above the field's prime, and the test key plus each point of small order but the identity."""
    torsion = [(0, 1)]
    for _ in range(7):
        torsion.append(add(torsion[-1], decompress(ORDER_8)))
    assert add(torsion[-1], torsion[1]) == (0, 1)
    out = [{'name': f'small order, {n}', 'key_hex': compress(t).hex(), 'expect': 'small_order'} for n, t in enumerate(torsion)]
    for name, y, sign in [('y = p, which is 0', P, 0), ('y = p + 1, which is 1', P + 1, 0), ('y = p + 3', P + 3, 0),
                          ('the identity with the sign bit', 1, 1), ('order 2 with the sign bit', P - 1, 1)]:
        out.append({'name': name, 'key_hex': (y | sign << 255).to_bytes(32, 'little').hex(), 'expect': 'encoding'})
    for n, t in enumerate(torsion[1:], 1):
        out.append({'name': f'the test key plus small order {n}', 'key_hex': compress(add(decompress(public), t)).hex(), 'expect': 'mixed_order'})
    return {'accepted_hex': public.hex(), 'refused': out}


def lay_out(suite: int, domain: str, scope: int, scope_id: bytes, key_id: bytes, payload: bytes) -> bytes:
    name = domain.encode('ascii')
    return (b'mycelium/sig/v3\0' + bytes([suite, len(name)]) + name + bytes([scope]) + scope_id + key_id
            + struct.pack('<Q', len(payload)) + payload)


def text(value: str) -> bytes:
    return struct.pack('<I', len(value.encode())) + value.encode()


# What a caller envelope states. The digest is of `application_payload`, the bytes the call hands to its handler.
CALLER = {
    'principal': 'oidc:https://idp.example/alice', 'gateway': '10.0.0.1:7946', 'scopes': ['mcp:invoke', 'kv:read'],
    'issued_at_ms': 1735214400123, 'application_payload': '{"aisle":4}', 'id': 113718690000000001,
    'target': '10.0.0.2:7946', 'target_process': 11072879113718690561, 'kind': 'skill.invoke', 'resource': 'skill:depot/dispatch@10.0.0.2:7946',
    # What travels beside the statement: any JSON here, for its layout is its own record's.
    'm': {'grant': {'mandate': {'term': 'r1'}, 'signature': 'c2ln'}, 'possession': 'cHJvb2Y='},
    'cm': {'term': 'c113718690000000001'},
    'cs': {'f': FLEET_ID.hex(), 'k': 'a2V5', 'sig': 'c2ln'},
    'cn': {'t': 1735214400000, 'i': '00000000000000ff', 'c': 7},
    'ot': 'eyJhbGciOiJSUzI1NiJ9.e30.c2ln',
}


def beside(c: dict) -> bytes:
    """`json.dumps` with sorted names and no spaces is RFC 8785 for the strings, integers and names used here."""
    return b''.join(bytes([c[k] is not None]) + text('' if c[k] is None else json.dumps(c[k], sort_keys=True, separators=(',', ':')))
                    for k in ('m', 'cm', 'cs', 'cn')) + bytes([c['ot'] is not None]) + text(c['ot'] or '')


def caller_envelope(c: dict) -> bytes:
    resource = c['resource']
    return (text(c['principal']) + text(c['gateway']) + struct.pack('<I', len(c['scopes'])) + b''.join(map(text, c['scopes']))
            + struct.pack('<Q', c['issued_at_ms']) + hashlib.sha256(c['application_payload'].encode()).digest()
            + struct.pack('<Q', c['id']) + text(c['target']) + struct.pack('<Q', c['target_process']) + text(c['kind'])
            + bytes([resource is not None]) + text(resource or '') + hashlib.sha256(beside(c)).digest())


# The end of a `call:` mandate's window, as its gateway wrote it.
CALL_WINDOW = {'gateway': 'node:10.0.0.1:7946', 'term': 'c113718690000000001', 'valid_until_ms': 1735214700123}


def call_window(w: dict) -> bytes:
    return text(w['gateway']) + text(w['term']) + struct.pack('<Q', w['valid_until_ms'])


# The name of a node's process, and when it started.
PROCESS = {'node': '10.0.0.1:7946', 'process': 11072879113718690561, 'started_ms': 1735214400123}


def identity_process(p: dict) -> bytes:
    return text(p['node']) + struct.pack('<QQ', p['process'], p['started_ms'])


# The word of a node that is full: the calls of one caller's that it did not run.
BUSY = {'callee': '10.0.0.1:7946', 'process': 11072879113718690561, 'caller': '10.0.0.2:7946', 'caller_process': 7, 'calls': [1, 11072879113718690562]}


def call_busy(b: dict) -> bytes:
    return (text(b['callee']) + struct.pack('<Q', b['process']) + text(b['caller']) + struct.pack('<Q', b['caller_process'])
            + struct.pack('<I', len(b['calls'])) + b''.join(struct.pack('<Q', c) for c in b['calls']))


# A door's use of a grant, or its release. `grant` is the holder and the term as the record's key names them.
GRANT_USE = {'kind': 'use', 'grant': 'bm9kZToxMC4wLjAuMzo3OTQ2/r1', 'door': 'gateway', 'node': '10.0.0.1:7946',
             'use': '00112233445566778899aabbccddeeff', 'at_ms': 1735214400123, 'until_ms': 1735218000000}


def grant_use(u: dict) -> bytes:
    return (bytes([{'use': 1, 'release': 2}[u['kind']]]) + b''.join(text(u[k]) for k in ('grant', 'door', 'node', 'use'))
            + struct.pack('<QQ', u['at_ms'], u['until_ms']))


# A node's refusal of a grant request; `grant` is the holder and the request as the record's key names them.
GRANT_REFUSAL = {'grant': 'bm9kZToxMC4wLjAuMzo3OTQ2/r1', 'node': '10.0.0.1:7946', 'issuer': 'token:fleet/treasurer', 'reason': 'not this season',
                 'at_ms': 1735214400123}


def grant_refusal(r: dict) -> bytes:
    return b''.join(text(r[k]) for k in ('grant', 'node', 'issuer', 'reason')) + struct.pack('<Q', r['at_ms'])


GRANT_REQUEST = {'schema': 'mycelium.grant-request/1', 'request': '0000000000000a01-10.0.0.1:7946-5d3c', 'agent': 'token:fleet/forecaster',
                 'asked_by': 'node:10.0.0.1:7946', 'node': '10.0.0.3:7946', 'tool': 'weather.forecast', 'operation': 'tools/call',
                 'resource': 'tool:weather.forecast@10.0.0.3:7946',
                 'arguments_digest': hashlib.sha256(b'{"city":"Lyon"}').hexdigest(), 'arguments': {'city': 'Lyon'},
                 'arguments_class': None, 'policy_revision': None, 'requested_at_ms': 1735214400123, 'expires_at_ms': 1735214460123}


def grant_request(r: dict) -> bytes:
    # RFC 8785 for these values: ASCII names and texts, and integers.
    return json.dumps(r, sort_keys=True, separators=(',', ':')).encode()


# A mandate, as its authority grants it, and that authority's statement of what it has revoked in the scope.
GRANT = {'holder': 'token:fleet/forecaster', 'established_by': 'node:10.0.0.1:7946', 'purpose': 'grant for request r1', 'scope': 'grant:r1',
         'operations': ['tools/call:tool:weather.forecast', 'bound:policy:rev-9'], 'epoch': 1, 'term': 'r1',
         'valid_from_ms': 1735214400123, 'valid_until_ms': 1735218000000}


def mandate_grant(m: dict) -> bytes:
    return (text('mycelium.mandate/grant/1') + b''.join(text(m[k]) for k in ('holder', 'established_by', 'purpose', 'scope'))
            + struct.pack('<I', len(m['operations'])) + b''.join(map(text, m['operations'])) + struct.pack('<Q', m['epoch'])
            + text(m['term']) + struct.pack('<QQ', m['valid_from_ms'], m['valid_until_ms']))


CHECKPOINT = {'authority': 'node:10.0.0.1:7946', 'scope': 'grant:r1', 'seq': 1, 'issued_at_ms': 1735214400123, 'revoked': []}


def mandate_checkpoint(c: dict) -> bytes:
    return (text('mycelium.mandate/revocation-checkpoint/1') + text(c['authority']) + text(c['scope'])
            + struct.pack('<QQI', c['seq'], c['issued_at_ms'], len(c['revoked'])) + b''.join(map(text, c['revoked'])))


# A knowledge record, as `KnowledgeRecord` reads in JSON. Its id is the digest of its payload, which names no id.
KINDS = {'Claim': 'claim', 'Observation': 'observation', 'Assessment': 'assessment', 'AcceptanceDecision': 'acceptance'}
LINKS = ['Supports', 'Challenges', 'DerivedFrom', 'Supersedes', 'Retracts', 'Adopts']


def knowledge_record(r: dict) -> bytes:
    return (text(f"mycelium.knowledge/{KINDS[r['kind']]}/1") + text(r['issuer']) + struct.pack('<Q', r['at_ms']) + text(r['subject'])
            + struct.pack('<I', len(r['body'])) + bytes(r['body']) + struct.pack('<I', len(r['links']))
            + b''.join(bytes([LINKS.index(l['kind']) + 1]) + text(l['target']['issuer']) + bytes(l['target']['digest']) for l in r['links']))


def record_of(issuer: str, kind: str, at_ms: int, subject: str, body: str, links: list[dict]) -> dict:
    r = {'issuer': issuer, 'kind': kind, 'at_ms': at_ms, 'subject': subject, 'body': list(body.encode()), 'links': links}
    return {'id': {'issuer': issuer, 'digest': list(hashlib.sha256(knowledge_record(r)).digest())}, **r}


def records_of(issuer: str) -> list[dict]:
    about = {'issuer': 'node:10.0.0.3:7946', 'digest': list(range(32))}
    first = record_of(issuer, 'Assessment', 1735214400123, 'release/forecast/2', 'sound', [{'kind': 'Supports', 'target': about}])
    return [first, record_of(issuer, 'Claim', 1735218000000, 'release/forecast/2', '', [
        {'kind': 'Retracts', 'target': first['id']}, {'kind': 'DerivedFrom', 'target': about}])]


# The head of a stream. Its digest, which the next head names as `prev`, is over its payload.
def knowledge_head(h: dict) -> bytes:
    prev = b'\0' if h['prev'] is None else b'\1' + bytes(h['prev'])
    return (text('mycelium.knowledge/head/1') + text(h['issuer']) + text(h['stream']) + struct.pack('<Q', h['seq']) + prev
            + text(h['record']['issuer']) + bytes(h['record']['digest']))


def heads_of(issuer: str) -> list[dict]:
    first, second = [r['id'] for r in records_of(issuer)]
    genesis = {'issuer': issuer, 'stream': 'releases', 'record': first, 'seq': 1, 'prev': None}
    return [genesis, {**genesis, 'record': second, 'seq': 2, 'prev': list(hashlib.sha256(knowledge_head(genesis)).digest())}]


# An operator's statement of who is one cohort. The members are in the order of their bytes, each once.
COHORT = {'operator': 'operator:acme', 'cohort': 'depot', 'seq': 3, 'members': ['node:10.0.0.3:7946', 'token:fleet/forecaster'],
          'valid_from_ms': 1735214400123, 'valid_until_ms': 1735218000000}


def knowledge_cohort(c: dict) -> bytes:
    return (text('mycelium.knowledge/cohort/1') + text(c['operator']) + text(c['cohort'])
            + struct.pack('<QQQI', c['seq'], c['valid_from_ms'], c['valid_until_ms'], len(c['members'])) + b''.join(map(text, c['members'])))


# What a holder of rights says it holds. Lengths take eight bytes here.
RIGHTS = {'holder': 'node:10.0.0.3:7946', 'seq': 7, 'totals': [['gpu-slots', 4], ['installs', 2]]}


def rights_head(h: dict) -> bytes:
    long = lambda value: struct.pack('<Q', len(value.encode())) + value.encode()
    return (long(h['holder']) + struct.pack('<QQ', h['seq'], len(h['totals']))
            + b''.join(long(resource) + struct.pack('<Q', units) for resource, units in h['totals']))

def lp(value: bytes) -> bytes:
    return struct.pack('<I', len(value)) + value


# A client's own signature on one call: who calls, what, on which arguments, when, and which of this client's calls it is.
CLIENT_CALL = {'principal': 'token:fleet/forecaster', 'operation': 'tools/call', 'resource': 'tool:weather.forecast',
               'arguments_canonical': '{"city":"Lyon","days":3}', 'issued_at_ms': 1767225600000, 'instance_hex': '0123456789abcdef', 'counter': 5}


def client_call(c: dict) -> bytes:
    return (text(c['principal']) + text(c['operation']) + text(c['resource']) + hashlib.sha256(c['arguments_canonical'].encode()).digest()
            + struct.pack('<QQQ', c['issued_at_ms'], int(c['instance_hex'], 16), c['counter']))


# A holder's proof that a grant is its own, for one request.
POSSESSION = {'grant': GRANT, 'request_hex': b'one call'.hex()}


def possession(p: dict) -> bytes:
    return hashlib.sha256(mandate_grant(p['grant'])).digest() + lp(bytes.fromhex(p['request_hex']))


# A supervisor's answer to a grant request; `shown` is what it read of the request.
SHOWN = {'tool': 'weather.forecast', 'resource': 'tool:weather.forecast@10.0.0.1:7946', 'arguments_digest': 'c74a2b58148ec8b6',
         'request_expires_at_ms': 1735214460123}
DECISION = {'decider': 'token:fleet/treasurer', 'node': '10.0.0.1:7946', 'agent': 'token:fleet/forecaster', 'request': 'r1', 'decision': 'issue',
            'ttl_secs': 600, 'reason': None, 'issued_at_ms': 1735214400123, 'grade': 'service', 'shown': SHOWN}


def decision(d: dict) -> bytes:
    ttl, shown = '' if d['ttl_secs'] is None else str(d['ttl_secs']), d['shown']
    out = b''.join(map(text, (d['decider'], d['node'], d['agent'], d['request'], d['decision'], ttl, d['reason'] or '')))
    out += struct.pack('<Q', d['issued_at_ms']) + bytes([d['grade'] is not None]) + text(d['grade'] or '') + bytes([shown is not None])
    if shown:
        out += b''.join(text(shown[k]) for k in ('tool', 'resource', 'arguments_digest')) + struct.pack('<Q', shown['request_expires_at_ms'])
    return out


CONSENT = {**DECISION, 'decider': 'consent:fleet/richard', 'grade': 'tty'}

# The domains whose vectors hold a payload of the record's own layout, with what it states: the others' payloads are any bytes.
STATED = {
    'call/envelope': (caller_envelope, [CALLER, {**CALLER, 'target_process': 0, 'scopes': [], 'resource': None, 'm': None, 'cm': None, 'cs': None, 'cn': None, 'ot': None}]),
    'identity/process': (identity_process, [PROCESS, {**PROCESS, 'process': 1, 'started_ms': 0}]),
    'call/busy': (call_busy, [BUSY, {**BUSY, 'calls': [5]}]),
    'call/window': (call_window, [CALL_WINDOW, {**CALL_WINDOW, 'term': 'c7', 'valid_until_ms': 0}]),
    'mandate/grant': (mandate_grant, [GRANT, {**GRANT, 'holder': 'node:10.0.0.3:7946', 'scope': 'call:c7', 'term': 'c7', 'operations': []}]),
    'mandate/checkpoint': (mandate_checkpoint, [CHECKPOINT, {**CHECKPOINT, 'seq': 2, 'revoked': ['r1', 'r2']}]),
    'knowledge/member-record': (knowledge_record, records_of('node:10.0.0.1:7946')),
    'knowledge/member-head': (knowledge_head, heads_of('node:10.0.0.1:7946')),
    'knowledge/external-record': (knowledge_record, records_of('auditor:acme')),
    'knowledge/external-head': (knowledge_head, heads_of('auditor:acme')),
    'knowledge/cohort': (knowledge_cohort, [COHORT, {**COHORT, 'seq': 4, 'members': []}]),
    'rights/head': (rights_head, [RIGHTS, {**RIGHTS, 'totals': []}]),
    'mandate/possession': (possession, [POSSESSION, {**POSSESSION, 'request_hex': ''}]),
    'call/client': (client_call, [CLIENT_CALL, {**CLIENT_CALL, 'operation': 'skill.invoke', 'resource': 'skill:weather/r\u00e9sum\u00e9', 'arguments_canonical': '{}', 'counter': 6}]),
    'grant/decision-service': (decision, [DECISION, {**DECISION, 'decision': 'revoke', 'ttl_secs': None, 'reason': 'season over', 'grade': None, 'shown': None}]),
    'grant/decision-consent': (decision, [CONSENT, {**CONSENT, 'decision': 'refuse', 'ttl_secs': None, 'reason': 'not today'}]),
    'grant/use': (grant_use, [GRANT_USE, {**GRANT_USE, 'kind': 'release', 'door': 'provider'}]),
    'grant/request': (grant_request, [GRANT_REQUEST, {**GRANT_REQUEST, 'arguments': {'withheld': 'data class household', 'bytes': 15}, 'arguments_class': 'household'}]),
    'grant/refusal': (grant_refusal, [GRANT_REFUSAL, {**GRANT_REFUSAL, 'issuer': 'consent:fleet/richard', 'reason': ''}]),
}


def flipped(carried: bytes, at: int) -> dict:
    """The carried signature with the lowest bit of byte `at` changed, as pieces."""
    return {'carried': [{'at': 0, 'len': at}, {'hex': bytes([carried[at] ^ 1]).hex()}, {'at': at + 1, 'len': len(carried) - at - 1}]}


def cases(suite: int, scope: int, domain: str, carried: bytes, public: bytes, signed: bytes) -> list[dict]:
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
        out += [
            {'name': 'one bit of s', **flipped(carried, n - 1), 'expect': 'signature'},
            {'name': 'n - s for s', 'carried': [{'at': 0, 'len': 9}, {'hex': p256_with_s(carried[9:], low=False).hex()}], 'expect': 'p256_high_s'},
        ]
    if suite in (ED, PAIR):
        rest = [{'at': 73, 'len': 3309}] if suite == PAIR else []
        for name, half in (('S + L for S', s_plus_l(carried[9:73])), ('an R of small order', small_order_r(public[:32], signed)),
                           ('an R with a part of small order', mixed_order_r(public[:32], signed))):
            out.append({'name': name, 'carried': [{'at': 0, 'len': 9}, {'hex': half.hex()}, *rest],
                        'expect': 'pair_ed25519_half' if suite == PAIR else 'signature'})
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
    layout, stated = STATED.get(domain, (None, [None, None]))
    payloads = [layout(s) for s in stated] if layout else [b'a payload of ' + domain.encode() + b'\0\xff\r\n', b'']
    for payload, states in zip(payloads, stated):
        signed = lay_out(suite, domain, scope, scope_id, key_id, payload)
        carried = bytes([suite]) + key_id[:8] + b''.join(signer.sign(h, signed) for h in HALVES[suite])
        if suite == P256:
            carried = carried[:9] + p256_with_s(carried[9:], low=True)
        vectors.append({**({'states': states} if states else {}), 'payload_hex': payload.hex(), 'signed_bytes_hex': signed.hex(), 'signature': base64.b64encode(carried).decode()})
    return {
        'domain': domain, 'suite': suite, 'scope_kind': scope, 'scope_id_hex': scope_id.hex(),
        'secret_hex': {h: {'ed25519': ED_SEED, 'ml-dsa-65': ML_DSA_SEED, 'p256': P256_SCALAR}[h].hex() for h in HALVES[suite]},
        'public_key': base64.b64encode(public).decode(), 'key_id_hex': key_id.hex(),
        'vectors': vectors, 'cases': cases(suite, scope, domain, base64.b64decode(vectors[0]['signature']), public, bytes.fromhex(vectors[0]['signed_bytes_hex'])),
    }


# ── AgentFacts, as served ───────────────────────────────────────────────────────────────────

NODE = '127.0.0.1:9000'
# Each text is as Rust's serde_json writes it; each payload is its RFC 8785 form. The two write 2.0 and 1e-6 differently.
DOCUMENT = ('{"@context":"https://projectnanda.org/agentfacts/v0","capabilities":[{"id":"nlp/summarize","inputSchema":'
            '{"maximum":%s,"multipleOf":%s},"name":"nlp/summarize"}],"certification":{"alg":"ed25519","publicKey":"%s",'
            '"scheme":"self-certified"},"endpoints":{"adaptive_resolver":[],"static":[]},"id":"did:mycelium:127.0.0.1:9000",'
            '"issuedAt":1789000000000,"ttl":300}')
FIELD_VALUE = '{"budget":%s,"rate":%s,"zone":"eu-west"}'
AS_WRITTEN, AS_SIGNED = ('2.0', '1e-6'), ('2', '0.000001')


def agentfacts(signer: Signer) -> dict:
    out = agentfacts_of(signer, 'ed25519')
    # The same node and fleet stated by another key's holder: good signatures, which only a key known beforehand refuses.
    other = agentfacts_of(signer, 'ed25519-other', value='"not this node\'s"')
    out['another_signer'] = {'document': json.loads(other['document_served']), 'board': json.loads(other['board_served'])}
    return out


def agentfacts_of(signer: Signer, half: str, value: str | None = None) -> dict:
    public = signer.public(half)
    key, key_b64 = hashlib.sha256(b'mycelium/key/v3\0' + bytes([ED]) + public).digest(), base64.b64encode(public).decode()

    def signature(domain: str, payload: str, fleet: bytes = FLEET_ID) -> str:
        raw = signer.sign(half, lay_out(ED, domain, ORIGIN, fleet, key, payload.encode()))
        return base64.b64encode(bytes([ED]) + key[:8] + raw).decode()

    def payload_of(node: str) -> str:
        return '{"f":"load","n":"%s","t":1789000000000,"v":%s}' % (node, value or FIELD_VALUE % AS_SIGNED)

    payload, field_payload = DOCUMENT % (*AS_SIGNED, key_b64), payload_of(NODE)
    text = DOCUMENT % (*AS_WRITTEN, key_b64)
    served = '{"document":%s,"domain":"facts/document","fleet":"%s","public_key_b64":"%s","signature_b64":"%s"}' % (
        text, FLEET_ID.hex(), key_b64, signature('facts/document', payload))
    written, field_signature = value or FIELD_VALUE % AS_WRITTEN, signature('facts/field', field_payload)
    stored = '{"field":"load","value":%s,"issued_at_ms":1789000000000,"node":"%s","fleet":"%s","signature":"%s"}' % (
        written, NODE, FLEET_ID.hex(), field_signature)
    on_board = '{"field":"load","fleet":"%s","issued_at_ms":1789000000000,"node":"%s","signature":"%s","value":%s}' % (
        FLEET_ID.hex(), NODE, field_signature, written)
    document, field = json.loads(served), json.loads(stored)
    shaped = json.loads(field_payload)  # a document with a field's members

    def plain(message: str) -> bytes:
        return signer.sign(half, message.encode())

    old_field = {'field': 'load', 'value': json.loads(written), 'issued_at_ms': 1789000000000,
                 'signature': list(plain('{"f":"load","t":1789000000000,"v":%s}' % (FIELD_VALUE % AS_SIGNED)))}
    old_document = {'alg': 'ed25519', 'document': json.loads(text), 'public_key_b64': key_b64,
                    'signature_b64': base64.b64encode(plain(payload)).decode()}
    other_node, other_fleet = '127.0.0.1:9001', OTHER_FLEET_ID.hex()
    refused = [
        {'name': 'a document of a 2.x node', 'body': old_document, 'expect': 'not_this_form'},
        {'name': "a field's signature on a document", 'body': {**document, 'document': shaped, 'signature_b64': field_signature}, 'expect': 'signature'},
        {'name': 'a document said to be of another fleet', 'body': {**document, 'fleet': other_fleet}, 'expect': 'signature'},
        {'name': 'a changed document', 'body': {**document, 'document': {**document['document'], 'ttl': 301}}, 'expect': 'signature'},
        {'name': 'a document said to be a field', 'body': {**document, 'domain': 'facts/field'}, 'expect': 'another_kind'},
        {'name': 'a field of a 2.x node', 'at_node': NODE, 'body': old_field, 'expect': 'not_this_form'},
        {'name': "a field at another node's place", 'at_node': other_node, 'body': field, 'expect': 'another_node'},
        {'name': "a field rewritten to another node's", 'at_node': other_node, 'body': {**field, 'node': other_node}, 'expect': 'signature'},
        {'name': 'a field said to be of another fleet', 'at_node': NODE, 'body': {**field, 'fleet': other_fleet}, 'expect': 'signature'},
        {'name': "a document's signature on a field", 'at_node': NODE,
         'body': {**field, 'signature': signature('facts/document', field_payload)}, 'expect': 'signature'},
        {'name': 'a changed value', 'at_node': NODE, 'body': {**field, 'value': 'x'}, 'expect': 'signature'},
    ]
    return {
        '_doc': 'What a 3.0 node signs for AgentFacts (docs/reference/signatures.md): an edge document as agent-facts.json serves it, '
                'a field as facts/{node}/{field} stores it, and the board domain.json serves with it, each a JSON text, with the RFC '
                '8785 payload each signature covers. `refused` holds changed ones: without `at_node` a document, with it a field and '
                'the node whose place it stands at. `another_signer` holds a document and a board that state this node and this fleet, signed by '
                'another key: they verify, and only a reader that knows the node\'s key refuses them. Not in WIRE_DIGEST, which tells apart '
                'builds whose nodes talk to each other: a reader outside the fleet never sees it. Written by tests/fixtures/sig-v3/generate.py.',
        'secret_hex': ED_SEED.hex(), 'public_key_b64': key_b64, 'fleet': FLEET_ID.hex(), 'node': NODE,
        'document_served': served, 'document_payload': payload, 'field_stored': stored, 'field_payload': field_payload,
        'board_served': '{"domain":"facts/field","nodes":[{"fields":[%s],"node":"%s","public_key_b64":"%s"}]}' % (on_board, NODE, key_b64),
        'document_of_2x': old_document, 'field_of_2x': old_field, 'refused': refused,
    }


FACTS = HERE.parent / 'agentfacts' / 'vector.json'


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
        want['../agentfacts/vector.json'] = json.dumps(agentfacts(signer), indent=1) + '\n'
        want['refused-keys/ed25519.json'] = json.dumps(refused_keys(signer.public('ed25519')), indent=1) + '\n'
    if not check:
        for name, text in want.items():
            (HERE / name).parent.mkdir(exist_ok=True)
            (HERE / name).write_text(text)
        print(f'{len(want)} files written')
        return 0
    have = {str(p.relative_to(HERE)): p.read_text() for p in HERE.glob('**/*.json')}
    have['../agentfacts/vector.json'] = FACTS.read_text() if FACTS.exists() else ''
    wrong = sorted(n for n in want.keys() | have.keys() if want.get(n) != have.get(n))
    print('\n'.join(f'differs: {n}' for n in wrong) or f'{len(want)} files reproduced')
    return 1 if wrong else 0


if __name__ == '__main__':
    sys.exit(main())
