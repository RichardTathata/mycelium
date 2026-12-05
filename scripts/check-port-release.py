#!/usr/bin/env python3
"""No port picked by binding `:0` and releasing it (#897).

The idiom binds `127.0.0.1:0`, reads the port the OS chose and drops the socket, then has a node bind that number.
The port comes from the OS ephemeral range, which is where every outbound connection on the host draws its source
port; between the release and the node's bind, such a connection (or another `bind(:0)`) can take it, and the node's
start fails with `AddrInUse`. It flaked `tests/causal_closure.rs` in the v2.41.0 release gates, after the wiki had
recorded the idiom as gone from `tests/` — it came back in new files. Use `test_util::alloc_port` (or
`tests/support/ports.rs` where `test-util` is not enabled), or keep the bound socket and hand it over; for a port that
must refuse connects, a free port below the ephemeral range (`mycelium-core/src/writer.rs::refusing_port`).

Shapes caught, in tracked `.rs`, `.py` and `.sh` files:
  R1  Rust, the listener a temporary: `…bind("127.0.0.1:0")….local_addr()` in one expression.
  R2  Rust, a named socket bound to `:0` and then `drop(name)`-ed, or whose `name.local_addr()….port()` is the tail
      expression of a block (the socket drops as the block ends), within the next six lines.
  R3  Python (also inside a shell `python3 -c`), `.bind((host, 0))` with `getsockname` within three lines and no
      listen/serve: a socket opened only to learn a number.
Not caught, stated: sockets collected into a value that is dropped later (`examples/coop`'s old `alloc_ports`, which
held n listeners in a `Vec` until it returned), a socket moved into a function that drops it, a port read through a
helper this script does not know, and an address built at run time. Review covers those.

A line that keeps its socket deliberately can say so with the comment `port-release: kept`.
`--self-test` plants each shape in a scratch tree and expects every one to be named.
"""
import os, re, subprocess, sys, tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ZERO = r'"(?:127\.0\.0\.1|0\.0\.0\.0|localhost|\[::1\]):0"'
R1 = re.compile(r"bind\(\s*" + ZERO + r"\s*\)(?:\.await)?\s*\.\s*(?:unwrap\(\)|expect\([^)]*\))\s*\.\s*local_addr\(\)")
R2_LET = re.compile(r"\blet\s+(?:mut\s+)?([A-Za-z_]\w*)\s*(?::[^=]+)?=.*\bbind\(\s*" + ZERO)
R3_BIND = re.compile(r"""\.bind\(\(\s*["'](?:127\.0\.0\.1|0\.0\.0\.0|localhost|)["']\s*,\s*0\s*\)\)""")
KEPT = "port-release: kept"


def scan_text(path, text):
    found = []
    lines = text.splitlines()
    if path.endswith(".rs"):
        for i, line in enumerate(lines):
            if KEPT in line:
                continue
            if R1.search(line):
                found.append((path, i + 1, "R1", line.strip()))
                continue
            m = R2_LET.search(line)
            if not m:
                continue
            name = m.group(1)
            for j in range(i + 1, min(i + 7, len(lines))):
                nxt = lines[j]
                if re.search(r"\bdrop\(\s*" + re.escape(name) + r"\s*\)", nxt) or \
                   re.match(r"\s*" + re.escape(name) + r"\.local_addr\(\).*\.port\(\)\s*$", nxt):
                    found.append((path, i + 1, "R2", line.strip()))
                    break
    if path.endswith((".py", ".sh")):
        for i, line in enumerate(lines):
            if KEPT in line or not R3_BIND.search(line):
                continue
            window = "\n".join(lines[max(0, i - 3): i + 4])
            if "getsockname" in window and not re.search(r"\.listen\(|serve_forever|HTTPServer", window):
                found.append((path, i + 1, "R3", line.strip()))
    return found


def tracked(root):
    out = subprocess.run(["git", "-C", root, "ls-files", "*.rs", "*.py", "*.sh"], capture_output=True, text=True, check=True)
    return [p for p in out.stdout.splitlines() if p != "scripts/check-port-release.py"]


def scan(root, paths):
    found = []
    for rel in paths:
        try:
            with open(os.path.join(root, rel), encoding="utf-8") as f:
                found += scan_text(rel, f.read())
        except (OSError, UnicodeDecodeError):
            continue
    return found


PLANTS = {
    "r1.rs": ('fn free_port() -> u16 {\n    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()\n}\n', "R1"),
    "r1_async.rs": ('let p = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind").local_addr().unwrap().port();\n', "R1"),
    "r2_drop.rs": ('let l = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");\nlet p = l.local_addr().expect("bound").port();\ndrop(l);\np\n', "R2"),
    "r2_block.rs": ('let port = {\n    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();\n    l.local_addr().unwrap().port()\n};\n', "R2"),
    "r2_udp.rs": ('let s = UdpSocket::bind("127.0.0.1:0").await.unwrap();\nlet port = s.local_addr().unwrap().port();\ndrop(s);\n', "R2"),
    "r3.sh": ("""free_port() { python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()'; }\n""", "R3"),
    "r3.py": ('s = socket.socket()\ns.bind(("127.0.0.1", 0))\nport = s.getsockname()[1]\ns.close()\n', "R3"),
}
CLEAN = {
    "kept.rs": ('let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();\nlet port = listener.local_addr().unwrap().port();\ntokio::spawn(async move { axum::serve(listener, app).await.unwrap() });\n'),
    "pair.rs": ('let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();\nlet addr = listener.local_addr().unwrap();\nlet w = TcpStream::connect(addr).await.unwrap();\n'),
    "alloc.rs": ('if std::net::TcpListener::bind(("127.0.0.1", p)).is_ok() {\n    return p;\n}\n'),
    "stub.py": ('server = ThreadingHTTPServer(("127.0.0.1", 0), _Stub)\nport = server.server_address[1]\n'),
    "marked.rs": ('let p = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port(); // port-release: kept\n'),
}


def self_test():
    with tempfile.TemporaryDirectory() as d:
        for name, (body, _) in PLANTS.items():
            with open(os.path.join(d, name), "w") as f:
                f.write(body)
        for name, body in CLEAN.items():
            with open(os.path.join(d, name), "w") as f:
                f.write(body)
        found = scan(d, list(PLANTS) + list(CLEAN))
    named = {(p, rule) for p, _, rule, _ in found}
    bad = [f"{n}: planted {rule}, not named" for n, (_, rule) in PLANTS.items() if (n, rule) not in named]
    bad += [f"{p}: clean, but named {rule}" for p, _, rule, _ in found if p in CLEAN]
    if bad:
        print("check-port-release self-test FAILED:\n  " + "\n  ".join(bad))
        return 1
    print(f"check-port-release self-test: {len(PLANTS)} planted shapes named, {len(CLEAN)} clean ones passed")
    return 0


def main():
    if "--self-test" in sys.argv[1:]:
        return self_test()
    found = scan(ROOT, tracked(ROOT))
    if found:
        print(f"check-port-release: {len(found)} port(s) picked by binding :0 and releasing it (#897):")
        for path, line, rule, text in found:
            print(f"  {path}:{line} [{rule}] {text}")
        print("Use test_util::alloc_port (tests/support/ports.rs without test-util), or keep the bound socket.")
        return 1
    print("check-port-release: no port picked by binding :0 and releasing it")
    return 0


if __name__ == "__main__":
    sys.exit(main())
