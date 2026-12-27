#!/usr/bin/env python3
"""A released 2.46.0 node and this build refuse each other, and neither keeps nor passes on anything of the other's.

    scripts/test-wire-refusal.py --new target/debug/mycelium                      # downloads the 2.46.0 binary once
    scripts/test-wire-refusal.py --new target/debug/mycelium --old <path>         # uses that one

Five nodes on this machine, without TLS (with it, the two are already refused at the handshake: a 3.0 fleet has another
CA). A node that is up before the other dials it: `old` is told of `new`, and `new2` of `old`. `old2` is told of `old` alone and
`new3` of `new` alone. Two keys are written in each release. They must reach every node of the same release, which
shows that each release still gossips, and be on no node of the other. `new` must refuse `old` at both doors, count it and say
in its log, at most once a minute, what to do; `old` must name the version it refused; and `old2` and `new3` must never meet the other release,
since nobody told them of it.
"""
import argparse
import hashlib
import http.client
import io
import json
import os
import platform
import re
import socket
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.request
from pathlib import Path

RELEASE = 'https://github.com/RichardTathata/mycelium/releases/download/v2.46.0'
SHA256 = {
    'linux-x86_64': '9acee6410794a2301af276001056c79f01f9d688c5d3e7f6080e7fefce5a3514',
    'macos-aarch64': 'a24be01ff6347f95a4962f1e7a623c346fcd75d01993e0aedb1683c06975c4d7',
}
DEADLINE_S = 60
DOWNLOAD_S, WAITS_S = 60, (5, 15, 30)


def untested(why):
    """Ends the run, naming a failure that says nothing about the wire."""
    sys.exit(f'could not download 2.46.0; the wire was not tested: {why}')


def fetched(url: str, is_it) -> bytes:
    """What `url` holds, tried once more after each wait in WAITS_S, also where the answer came whole and is another file (a
    proxy's page, with status 200): `is_it` says. Each try is over within DOWNLOAD_S."""
    for wait in (*WAITS_S, None):
        try:
            end, parts = time.monotonic() + DOWNLOAD_S, []
            with urllib.request.urlopen(url, timeout=20) as r:
                while part := r.read(1 << 16):
                    parts.append(part)
                    if time.monotonic() > end:
                        raise TimeoutError(f'not finished within {DOWNLOAD_S} s')
                length = r.headers.get('content-length')
            data = b''.join(parts)
            if length and len(data) != int(length):
                raise OSError(f'{len(data)} bytes of {length}')
            if not is_it(data):
                raise OSError(f'{len(data)} bytes that are not the archive this script pins')
            return data
        except (OSError, http.client.HTTPException) as e:
            if wait is None:
                untested(f'{url}: {e!r}')
            print(f'download failed ({e!r}); again in {wait} s', file=sys.stderr)
            time.sleep(wait)


def released(into: Path, cache: Path) -> Path:
    system = {'Linux': 'linux', 'Darwin': 'macos'}.get(platform.system())
    machine = {'arm64': 'aarch64'}.get(platform.machine(), platform.machine())
    target = f'{system}-{machine}'
    if target not in SHA256:
        sys.exit(f'no 2.46.0 binary is pinned for {target}; pass --old')
    name, want = f'mycelium-2.46.0-{target}', SHA256[target]
    kept = cache / f'{want}.tar.gz'

    def is_it(data):
        return hashlib.sha256(data).hexdigest() == want
    # The cache is only ever a shortcut: what it holds is checked as a download is, and a run goes on without it.
    try:
        data = kept.read_bytes()
    except OSError:
        data = b''
    if not is_it(data):
        data = fetched(f'{RELEASE}/{name}.tar.gz', is_it)
        try:
            cache.mkdir(parents=True, exist_ok=True)
            part = cache / f'{want}.{os.getpid()}'
            part.write_bytes(data)
            part.replace(kept)
        except OSError as e:
            print(f'the 2.46.0 archive is not kept, so the next run downloads it again: {cache} cannot be written ({e})', file=sys.stderr)
    with tarfile.open(fileobj=io.BytesIO(data)) as tar:
        tar.extract(f'{name}/mycelium', into, filter='data')
    return into / name / 'mycelium'


def free_ports(n: int) -> list:
    """Ports free now for TCP and UDP, below the range the system draws from, as `test_util::alloc_port`'s are."""
    ports, first = [], 16000 + os.getpid() * 37 % 16000
    for i in range(16000):
        port = 16000 + (first - 16000 + i) % 16000
        with socket.socket() as t, socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as u:
            try:
                t.bind(('127.0.0.1', port))
                u.bind(('127.0.0.1', port))
            except OSError:
                continue
        ports.append(port)
        if len(ports) == n:
            return ports
    sys.exit(f'no {n} free ports')


class Node:
    def __init__(self, name, binary, dir, port, http, peers):
        self.name, self.id, self.http = name, f'127.0.0.1:{port}', http
        self.log_path = dir / f'{name}.log'
        home = dir / name
        home.mkdir()
        env = {k: v for k, v in os.environ.items() if not k.startswith('GOSSIP_')}
        env |= {'GOSSIP_HTTP_PORT': str(http), 'RUST_LOG': 'info', 'NO_COLOR': '1'}
        self.process = subprocess.Popen(
            [str(Path(binary).resolve()), '--port', str(port), *(['--peers', ','.join(peers)] if peers else [])],
            cwd=home, env=env, stdin=subprocess.DEVNULL, stdout=self.log_path.open('w'), stderr=subprocess.STDOUT)

    def log(self):
        return re.sub(r'\x1b\[[0-9;]*m', '', self.log_path.read_text(errors='replace'))

    def call(self, path, body=None):
        data = None if body is None else json.dumps(body).encode()
        request = urllib.request.Request(f'http://127.0.0.1:{self.http}{path}', data, {'content-type': 'application/json'})
        with urllib.request.urlopen(request, timeout=5) as r:
            return json.loads(r.read() or b'null')

    def keys(self):
        return self.call('/gateway/kv/keys')['keys']

    def has(self, key):
        return key in self.keys()


def until(what, nodes, condition):
    end = time.monotonic() + DEADLINE_S
    last = None
    while time.monotonic() < end:
        try:
            if condition():
                return
            last = None
        except (OSError, ValueError) as e:
            last = e
        time.sleep(0.2)
    for n in nodes:
        print(f'--- {n.name} ---\n' + '\n'.join(n.log().splitlines()[-25:]), file=sys.stderr)
    sys.exit(f'FAILED: not within {DEADLINE_S} s: {what}' + (f' ({last})' if last else ''))


def main():
    args = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    args.add_argument('--new', required=True, help='this build')
    args.add_argument('--old', help='a 2.46.0 binary; without it the released one is downloaded')
    args.add_argument('--cache', type=Path, default=Path.home() / '.cache/mycelium-releases', help='where the download is kept')
    args = args.parse_args()
    with tempfile.TemporaryDirectory(prefix='wire-refusal-') as tmp:
        tmp = Path(tmp)
        old_binary = Path(args.old) if args.old else released(tmp, args.cache)
        version = subprocess.run([old_binary, '--version'], capture_output=True, text=True, check=True).stdout.strip()
        if version != 'mycelium 2.46.0':
            sys.exit(f'{old_binary} is {version!r}, not 2.46.0')
        p = free_ports(10)
        nodes, began = [], time.monotonic()
        try:
            def start(name, binary, i, peers):
                nodes.append(Node(name, binary, tmp, p[i], p[5 + i], peers))
                until(f'{name} answers /stats', nodes, lambda: nodes[-1].call('/stats'))
                return nodes[-1]
            # One at a time, each writing until the peer it was told of has refused a frame of its own: a node sends its
            # writes to the peers it was given, until its failure detector gives them up a few seconds later.
            def refused(door):
                return new.call('/stats')['wire_version_refused_by_door'][door] > 0

            def write(node, key):
                return node.call('/gateway/kv', {'key': key, 'value_b64': 'dg=='})
            new = start('new', args.new, 0, [])
            old = start('old', old_binary, 1, [new.id])
            until('the new node refuses a frame of the old one', nodes, lambda: write(old, 'app/written-on-old') and refused('frame'))
            until('the new node refuses a datagram of the old one', nodes, lambda: refused('datagram'))
            new2 = start('new2', args.new, 2, [new.id, old.id])
            until('the old node refuses a frame of a new one', nodes,
                  lambda: write(new2, 'app/written-on-new') and 'Unsupported wire version 13' in old.log())
            old2 = start('old2', old_binary, 3, [old.id])
            new3 = start('new3', args.new, 4, [new.id])
            olds, news = (old, old2), (new, new2, new3)
            until('each key reaches every node of its release', nodes,
                  lambda: old2.has('app/written-on-old') and all(n.has('app/written-on-new') for n in news))
            # A second write each way, now that both sides have met, and time for it to spread.
            write(old, 'app/second-on-old')
            write(new, 'app/second-on-new')
            until('the second keys spread within each release', nodes,
                  lambda: old2.has('app/second-on-old') and all(n.has('app/second-on-new') for n in news))

            wrong = []
            for n, theirs, others in [*((n, 'new', news) for n in olds), *((n, 'old', olds) for n in news)]:
                keys = n.keys()
                wrong += [f'{n.name} holds {k}' for k in (f'app/written-on-{theirs}', f'app/second-on-{theirs}') if k in keys]
                # A node writes records about itself under keys that name it: none of another release's.
                wrong += [f"{n.name} holds {o.name}'s {k}" for o in others for k in keys if o.id in k]
            if new3.call('/stats')['wire_version_refused']:
                wrong.append('a 2.46 node reached new3, or was reached by it: an address was passed on')
            if 'Unsupported wire version' in old2.log():
                wrong.append('a node of this build reached old2: an address was passed on')
            warned = [line for line in new.log().splitlines() if 'refused a peer of another wire version' in line]
            allowed = 1 + int(time.monotonic() - began) // 60
            if not 1 <= len(warned) <= allowed or 'no 2.x node joins a 3.0 fleet' not in warned[0]:
                wrong.append(f'the new node should warn at most once a minute, with what to do; it logged {warned}')
            if wrong:
                sys.exit('FAILED:\n  ' + '\n  '.join(wrong))
            print(f"ok: 2.46.0 and this build refuse each other ({new.call('/stats')['wire_version_refused_by_door']}), "
                  'and neither holds anything of the other')
        finally:
            for n in nodes:
                n.process.terminate()
            for n in nodes:
                try:
                    n.process.wait(10)
                except subprocess.TimeoutExpired:
                    n.process.kill()


main()
