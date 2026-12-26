#!/usr/bin/env python3
"""Writes `13.txt`, the bytes of every message two nodes exchange at wire version 13, one `<name> <hex>` a line.

No Mycelium code is used: the layout is written out here, from the rules in `mycelium-core/src/codec.rs`, and the Rust
tests compare what they write and read with the file.

    python3 tests/fixtures/wire/generate.py            # write
    python3 tests/fixtures/wire/generate.py --check    # compare, write nothing

`frame/…` is a whole TCP frame, `datagram/…` a whole UDP datagram, `consensus/…` the payload of a consensus signal, and
`consensus-signed` the payload under `[tls]`. When a frame may change is at `WIRE_VERSION` in
`mycelium-core/src/framing.rs`. `2.46.0.txt` is a capture, not written here.
"""
import struct
import sys
from pathlib import Path

WIRE, DATAGRAM = 13, 3


# ── The layout: little-endian fixed-width integers, 8-byte lengths, 4-byte variant numbers, fields in order ──

def u8(n): return struct.pack('<B', n)
def u32(n): return struct.pack('<I', n)
def u64(n): return struct.pack('<Q', n)
def flag(b): return u8(1 if b else 0)
def blob(b): return u64(len(b)) + b
def text(s): return blob(s.encode())
def opt(b): return u8(0) if b is None else u8(1) + b
def seq(items): return u64(len(items)) + b''.join(items)
def variant(n, *fields): return u32(n) + b''.join(fields)
def node(port): return text(f'127.0.0.1:{port}')


CLUSTER = variant(0)
def group(g): return variant(1, text(g))
def individual(port): return variant(2, node(port))
def groups(*gs): return variant(3, seq([text(g) for g in gs]))


# ── TCP frames ──

def frame(payload): return struct.pack('>I', 1 + len(payload)) + u8(WIRE) + payload


def update(tombstone, value):
    return (u64(0xDEADBEEF01020304) + u64(42) + u8(7) + flag(tombstone) + u64(0x0001000200030004)
            + text('cap/n/k') + blob(value))


def entry(key, value, stamp, tombstone): return text(key) + blob(value) + u64(stamp) + flag(tombstone)


def signal(ttl, nonce, scope, kind, payload, stamp):
    return variant(4, u8(ttl), u64(nonce), node(7000), scope, text(kind), blob(payload),
                   opt(None if stamp is None else u64(stamp)))


FRAMES = {
    'data': variant(0, update(False, b'')),
    'data-tombstone': variant(0, update(True, b'hello world payload')),
    'ping-alone': variant(1, node(7000), seq([])),
    'ping': variant(1, node(7000), seq([node(7001), node(7002)])),
    'state-request-no-digest': variant(2, node(7000), u64(0), seq([])),
    'state-request': variant(2, node(7000), u64(99), seq([u64(0), u64(1), u64(2**64 - 1), u64(42)])),
    'state-response-empty': variant(3, seq([])),
    'state-response': variant(3, seq([entry('k1', b'v1', 5, False), entry('k2', b'', 6, True)])),
    'signal-cluster': signal(3, 1, CLUSTER, 'sys.x', b'p', None),
    'signal-group-ordered': signal(4, 2, group('g'), 'g.x', b'', 123),
    'signal-individual': signal(5, 3, individual(7009), 'i.x', b'zz', None),
    'signal-groups': signal(6, 4, groups('a', 'b'), 'gs.x', b'', 0),
    'signed-data': variant(5, update(True, b'hello world payload'), u64(7), b'\xab' * 32, b'\xcd' * 32),
}

# ── Failure-detector datagrams ──

ALIVE, SUSPECT, DEAD = variant(0), variant(1), variant(2)
def member(port, incarnation, status): return node(port) + u64(incarnation) + status


DATAGRAMS = {
    'ping': variant(0, u64(7), node(8000), seq([member(8003, 0, ALIVE), member(8004, 2, SUSPECT), member(8005, 3, DEAD)])),
    'ack': variant(1, u64(7), node(8001), seq([])),
    'ping-req': variant(2, u64(42), node(8000), node(8002)),
    'ping-req-ack': variant(3, u64(42), node(8002)),
}

# ── Consensus messages ──

SLOT, VOTER, PROPOSER = text('lock/x'), node(9001), node(9002)
D1, D2, D3 = b'\x11' * 32, b'\x22' * 32, b'\x33' * 32
VALUE, OLD, NEW = blob(b'an envelope'), text('old'), text('new')
ELECTORATE = u64(4) + D3
UNKNOWN, NO_GROUP, IN_OLD = variant(0), variant(1), variant(2, OLD)
MANIFEST_ENTRY = (SLOT + flag(True) + u64(6) + opt(u64(77)) + u64(5) + opt(D1) + opt(VALUE) + flag(True))

CONSENSUS = {
    'nack': variant(0, SLOT, u64(9)),
    'vote-for-value': variant(1, SLOT, u64(5), VOTER, D1, opt(seq([text('eu'), text('eu-1')]))),
    'vote-for-value-no-locality': variant(1, SLOT, u64(5), VOTER, D1, opt(None)),
    'prepare': variant(2, SLOT, u64(5), PROPOSER),
    'prepare-ack': variant(3, SLOT, u64(5), VOTER, u64(4), opt(D1), opt(VALUE), flag(True), opt(D2)),
    'propose': variant(4, SLOT, u64(5), VALUE, PROPOSER),
    'promise': variant(5, SLOT, u64(9), u64(4), opt(VALUE), flag(False)),
    'commit': variant(6, SLOT, u64(5), VALUE),
    'prepare-in': variant(7, SLOT, u64(5), PROPOSER, ELECTORATE),
    'propose-in': variant(8, SLOT, u64(5), VALUE, PROPOSER, ELECTORATE),
    'stale-electorate': variant(9, SLOT, VOTER, ELECTORATE),
    'carry-manifest-request': variant(10, OLD, NEW, PROPOSER, opt(SLOT), u64(8)),
    'carry-prepare': variant(11, SLOT, u64(5), PROPOSER, ELECTORATE, OLD),
    'carry-propose': variant(12, SLOT, u64(5), VALUE, PROPOSER, ELECTORATE, OLD),
    'carry-manifest-page': variant(13, OLD, NEW, VOTER, opt(None), u64(8), seq([MANIFEST_ENTRY]), flag(True)),
    'carry-prepare-tagged': variant(14, SLOT, u64(5), PROPOSER, ELECTORATE, OLD),
    'prepare-ack-tagged': variant(15, SLOT, u64(5), VOTER, u64(4), opt(D1), opt(None), flag(True), opt(None), IN_OLD),
    'prepare-ack-tagged-no-group': variant(15, SLOT, u64(5), VOTER, u64(4), opt(D1), opt(None), flag(True), opt(None), NO_GROUP),
    'prepare-ack-tagged-unknown': variant(15, SLOT, u64(5), VOTER, u64(0), opt(None), opt(None), flag(False), opt(None), UNKNOWN),
}
# The message, its signer, and the carried signature: suite 1, an 8-byte key hint, 64 bytes. Not a signature of anything:
# what is signed is pinned in tests/fixtures/sig-v3/consensus__message.json.
SIGNED = blob(CONSENSUS['nack']) + VOTER + blob(u8(1) + b'\xaa' * 8 + b'\xbb' * 64)


def main():
    lines = ['# Written by generate.py beside this file. `<name> <hex>`.']
    lines += [f'frame/{n} {frame(b).hex()}' for n, b in FRAMES.items()]
    lines += [f'datagram/{n} {(u8(DATAGRAM) + b).hex()}' for n, b in DATAGRAMS.items()]
    lines += [f'consensus/{n} {b.hex()}' for n, b in CONSENSUS.items()]
    lines += [f'consensus-signed {SIGNED.hex()}']
    out, path = '\n'.join(lines) + '\n', Path(__file__).resolve().parent / f'{WIRE}.txt'
    if '--check' in sys.argv[1:]:
        if not path.exists() or path.read_text() != out:
            sys.exit(f'{path} is not what generate.py writes')
    else:
        path.write_text(out)


main()
