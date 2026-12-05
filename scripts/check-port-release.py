#!/usr/bin/env python3
"""No port picked by binding to port 0 and releasing it, and no hard-coded harness port in 16000..32000 (#897).

The idiom binds `127.0.0.1:0`, reads the port the OS chose, releases the socket and has a node bind that number. The
number comes from the OS ephemeral range. Every other `bind(:0)` on the host is served from that range, and on Linux
every outbound connection's source port too. Between the release and the node's bind another socket can take it, and
the node's start fails with `AddrInUse`. It failed `tests/causal_closure.rs` in the v2.41.0 release gates, after the
wiki had recorded the idiom as gone from `tests/`. Use `test_util::alloc_port` (`tests/support/ports.rs` where
`test-util` is not enabled), or keep the bound socket and hand it over. A port that must refuse connects comes from
the refusing band (`mycelium-core/src/writer.rs::refusing_port`, testing.md § Ports).

Shapes named. Each bind is read with the next six lines joined, so a rustfmt chain split over lines is seen:
  R1  Rust, the socket a temporary: a bind to port 0, then `.await`, `?`, `.unwrap()`, `.expect(…)` or
      `.unwrap_or*(…)`, then `.local_addr()`. That covers a function's or block's tail.
  R2  Rust, a socket named by `let` and bound to port 0, then `drop(name)` before its function ends, or
      `name.local_addr()…` as the tail expression of a block or function (the socket drops as it ends).
  R3  Rust, sockets bound to port 0 whose ports are read by `.map(|l| l.local_addr()…)` (collected numbers; the
      sockets usually drop).
  R4  Python (also in a shell `python3 -c`), `.bind((host, 0))` with `getsockname` within six lines either side
      and no `accept(`, `serve_forever` or `HTTPServer` there. A listener that is closed releases its port too, so
      `listen(` is no exemption.
  R5  JavaScript or TypeScript, `.listen(0…)` with `.close(` within eight lines.
  R6  A port literal in 16000..32000 in a shell script, a workflow or a compose file (`PORT=…`, `port: …`, `:NNNNN`,
      `--port NNNNN`, `-p NNNNN`). That band is `alloc_port`'s; a harness hard-codes ports below 16000.
Bind-to-port-0 forms: the strings `"127.0.0.1:0"`, `"0.0.0.0:0"`, `"localhost:0"`, `"[::1]:0"`, `"[::]:0"`, `":0"`;
the tuples `("127.0.0.1", 0)` and likewise, `(Ipv4Addr::…, 0)`; `SocketAddr::from(([…], 0))`.

Not caught, stated: a socket moved into a function that drops it, a port read through a helper this script does not
know, an address built at run time, and a function whose end the scan cannot find (it stops at the next `fn`).
Review covers those.

A site that holds or releases its socket deliberately is listed in `scripts/port-release-baseline.txt` as
`path:symbol` (its enclosing function), with a reason. A new site fails until it is added there in the open; a
baseline row that no longer matches a site fails too, so the baseline cannot outlive its sites. `--self-test` plants
each shape (and the baseline's two failure modes) in a scratch tree and expects each to be named.
"""
import os, re, subprocess, sys, tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASELINE = os.path.join(ROOT, "scripts", "port-release-baseline.txt")
WINDOW = 6

HOSTS = r"(?:127\.0\.0\.1|0\.0\.0\.0|localhost|::1|::)"
ZERO_RS = (r"(?:\"(?:127\.0\.0\.1|0\.0\.0\.0|localhost|\[::1\]|\[::\])?:0\""
           r"|\(\s*\"" + HOSTS + r"\"\s*,\s*0\s*\)"
           r"|\(\s*(?:std::net::)?(?:Ipv4Addr|Ipv6Addr|IpAddr)::\w+(?:\([^()]*\))?\s*,\s*0\s*\)"
           r"|(?:std::net::)?SocketAddr(?:V4|V6)?::from\(\(\s*\[[^\]]*\]\s*,\s*0\s*\)\))")
BIND_RS = re.compile(r"\bbind\(\s*&?\s*" + ZERO_RS)
CHAIN_STEP = re.compile(r"\s*(?:\.await\b|\?|\.\s*(?:unwrap|expect|unwrap_or\w*)\s*\()")
LOCAL_ADDR = re.compile(r"\s*\.\s*local_addr\(\)")
FN_START = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+(\w+)")
TEST_ATTR = re.compile(r"^\s*#\[(?:tokio::)?test\b")
# The last `let` before the bind, on its line or the one above (rustfmt splits `let l =` from a long call).
LET_NAME = re.compile(r"(?s).*\blet\s+(?:mut\s+)?([A-Za-z_]\w*)\s*(?::[^=;]+)?=\s*[^;]*$")
PY_BIND = re.compile(r"""\.bind\(\(\s*["'](?:127\.0\.0\.1|0\.0\.0\.0|localhost|::1|::|)["']\s*,\s*0\s*\)\)""")
JS_LISTEN0 = re.compile(r"\.listen\(\s*0\b")
FIXED = re.compile(r"(?:(?i:port)\w*[\"']?\s*[=:]\s*[\"']?(?:\$\{\w+:-)?|--port[= ]|\s-p\s+|:)"
                   r"(1[6-9]\d{3}|2\d{4}|3[01]\d{3})(?!\d)")


def close_paren(text, i):
    """Index just past the `)` matching the `(` at text[i]."""
    depth = 0
    for j in range(i, len(text)):
        if text[j] == "(":
            depth += 1
        elif text[j] == ")":
            depth -= 1
            if depth == 0:
                return j + 1
    return len(text)


def chain_reaches_local_addr(text, k):
    """From text[k] (just past the bind call), do `.await`/`?`/unwrap-like steps lead to `.local_addr()`?"""
    while True:
        if LOCAL_ADDR.match(text, k):
            return True
        m = CHAIN_STEP.match(text, k)
        if not m:
            return False
        k = m.end()
        if text[k - 1] == "(":
            k = close_paren(text, k - 1)


def enclosing(lines, i, kind):
    for j in range(i, -1, -1):
        line = lines[j]
        if kind == "rs":
            m = FN_START.match(line)
        elif kind == "py":
            m = re.match(r"\s*(?:async\s+)?def\s+(\w+)", line)
        elif kind == "js":
            m = re.match(r"\s*(?:export\s+)?(?:async\s+)?function\s+(\w+)|\s*(?:it|test|describe)\(\s*[\"'`]([^\"'`]+)", line)
        else:
            m = re.match(r"\s*(?:function\s+)?([A-Za-z_][\w-]*)\s*\(\)\s*\{", line)
        if m:
            return next(g for g in m.groups() if g)
    return "-"


def fn_end(lines, i):
    """The line index where the function holding line i ends, approximated by the next `fn` or test attribute."""
    for j in range(i + 1, min(len(lines), i + 400)):
        if FN_START.match(lines[j]) or TEST_ATTR.match(lines[j]):
            return j
    return min(len(lines), i + 400)


def scan_rust(path, lines):
    found = []
    for i, line in enumerate(lines):
        for m in BIND_RS.finditer(line):
            joined = "\n".join(lines[i:i + WINDOW + 1])
            start = m.start()
            open_at = line.index("(", start)
            after_call = close_paren(joined, open_at)
            where = enclosing(lines, i, "rs")
            if chain_reaches_local_addr(joined, after_call):
                found.append((path, i + 1, "R1", where, line.strip()))
                continue
            if re.search(r"\.map\(\s*\|\s*(\w+)\s*\|\s*\1\s*\.\s*local_addr\(\)", joined[after_call:]):
                found.append((path, i + 1, "R3", where, line.strip()))
                continue
            before = (lines[i - 1] + "\n" if i > 0 else "") + line[:start]
            lm = LET_NAME.search(before)
            if not lm:
                continue
            name = re.escape(lm.group(1))
            end = fn_end(lines, i)
            body = "\n".join(lines[i + 1:end])
            tail = re.search(r"(?m)^\s*" + name + r"\s*\.\s*local_addr\(\)[^;{}]*\n\s*\}", "\n".join(lines[i + 1:i + WINDOW + 2]))
            if re.search(r"\bdrop\(\s*" + name + r"\s*\)", body) or tail:
                found.append((path, i + 1, "R2", where, line.strip()))
    return found


def scan_python(path, lines):
    found = []
    for i, line in enumerate(lines):
        if not PY_BIND.search(line):
            continue
        window = "\n".join(lines[max(0, i - WINDOW): i + WINDOW + 1])
        if "getsockname" in window and not re.search(r"\.accept\(|serve_forever|HTTPServer", window):
            found.append((path, i + 1, "R4", enclosing(lines, i, "py" if path.endswith(".py") else "sh"), line.strip()))
    return found


def scan_js(path, lines):
    found = []
    for i, line in enumerate(lines):
        if JS_LISTEN0.search(line) and ".close(" in "\n".join(lines[i:i + 9]):
            found.append((path, i + 1, "R5", enclosing(lines, i, "js"), line.strip()))
    return found


def scan_fixed(path, lines):
    found = []
    for i, line in enumerate(lines):
        if line.lstrip().startswith("#"):
            continue
        for m in FIXED.finditer(line):
            found.append((path, i + 1, "R6", "port:" + m.group(1), line.strip()))
    return found


def scan_text(path, text):
    lines = text.splitlines()
    found = []
    if path.endswith(".rs"):
        found += scan_rust(path, lines)
    if path.endswith((".py", ".sh")):
        found += scan_python(path, lines)
    if path.endswith((".ts", ".mjs", ".js")):
        found += scan_js(path, lines)
    if path.endswith((".sh", ".yml", ".yaml")):
        found += scan_fixed(path, lines)
    return found


def tracked(root):
    out = subprocess.run(["git", "-C", root, "ls-files", "*.rs", "*.py", "*.sh", "*.ts", "*.mjs", "*.js", "*.yml", "*.yaml"],
                         capture_output=True, text=True, check=True)
    return [p for p in out.stdout.splitlines() if p != "scripts/check-port-release.py" and "node_modules/" not in p]


def scan(root, paths):
    found = []
    for rel in paths:
        try:
            with open(os.path.join(root, rel), encoding="utf-8") as f:
                found += scan_text(rel, f.read())
        except (OSError, UnicodeDecodeError):
            continue
    return found


def read_baseline(path):
    rows = {}
    if not os.path.exists(path):
        return rows
    with open(path, encoding="utf-8") as f:
        for n, raw in enumerate(f, 1):
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            key, _, reason = line.partition("#")
            key = key.strip()
            if not reason.strip():
                raise SystemExit(f"{path}:{n}: a baseline row needs a reason after `#`: {line}")
            rows[key] = reason.strip()
    return rows


def judge(found, baseline):
    """(new findings, baselined findings, stale baseline keys)."""
    keys = {f"{p}:{sym}" for p, _, _, sym, _ in found}
    new = [f for f in found if f"{f[0]}:{f[3]}" not in baseline]
    held = [f for f in found if f"{f[0]}:{f[3]}" in baseline]
    stale = sorted(k for k in baseline if k not in keys)
    return new, held, stale


PLANTS = {
    # the first gate's shapes
    "r1.rs": ('fn free_port() -> u16 {\n    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()\n}\n', "R1"),
    "r1_async.rs": ('fn f() {\nlet p = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind").local_addr().unwrap().port();\n}\n', "R1"),
    "r2_drop.rs": ('fn f() -> u16 {\nlet l = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");\nlet p = l.local_addr().expect("bound").port();\ndrop(l);\np\n}\n', "R2"),
    "r2_block.rs": ('fn f() {\nlet port = {\n    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();\n    l.local_addr().unwrap().port()\n};\n}\n', "R2"),
    "r2_udp.rs": ('fn f() {\nlet s = UdpSocket::bind("127.0.0.1:0").await.unwrap();\nlet port = s.local_addr().unwrap().port();\ndrop(s);\n}\n', "R2"),
    "r4.sh": ("""free_port() { python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()'; }\n""", "R4"),
    "r4.py": ('def p():\n    s = socket.socket()\n    s.bind(("127.0.0.1", 0))\n    port = s.getsockname()[1]\n    s.close()\n    return port\n', "R4"),
    # #901's review: each of these passed the first gate (bc28b38b)
    "rv_rustfmt.rs": ('fn f() -> u16 {\n    std::net::TcpListener::bind("127.0.0.1:0")\n        .unwrap()\n        .local_addr()\n        .unwrap()\n        .port()\n}\n', "R1"),
    "rv_question.rs": ('fn f() -> std::io::Result<u16> {\n    Ok(std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())\n}\n', "R1"),
    "rv_unwrap_or.rs": ('fn f() -> u16 {\n    TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("bind: {e}")).local_addr().unwrap().port()\n}\n', "R1"),
    "rv_tuple.rs": ('fn f() -> u16 {\n    std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port()\n}\n', "R1"),
    "rv_tuple_v6.rs": ('fn f() -> u16 {\n    std::net::TcpListener::bind(("::1", 0)).unwrap().local_addr().unwrap().port()\n}\n', "R1"),
    "rv_socketaddr.rs": ('fn f() -> u16 {\n    TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).unwrap().local_addr().unwrap().port()\n}\n', "R1"),
    "rv_ipv4addr.rs": ('fn f() -> u16 {\n    TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port()\n}\n', "R1"),
    "rv_fn_tail.rs": ('fn f() -> u16 {\n    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();\n    l.local_addr().unwrap().port()\n}\n', "R2"),
    "rv_tail_multiline.rs": ('fn f() -> u16 {\n    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();\n    l.local_addr()\n        .unwrap()\n        .port()\n}\n', "R2"),
    "rv_let_split.rs": ('fn f() -> u16 {\n    let l =\n        std::net::TcpListener::bind("127.0.0.1:0").unwrap();\n    let p = l.local_addr().unwrap().port();\n    drop(l);\n    p\n}\n', "R2"),
    "rv_drop_far.rs": ('fn f() {\n    let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();\n    let p = busy.local_addr().unwrap().port();\n' + "    step();\n" * 9 + '    drop(busy);\n}\n', "R2"),
    "rv_map.rs": ('pub fn alloc_ports(n: usize) -> Vec<u16> {\n    let ls: Vec<_> = (0..n).map(|_| std::net::TcpListener::bind("127.0.0.1:0").expect("bind")).collect();\n    ls.iter()\n        .map(|l| l.local_addr().expect("addr").port())\n        .collect()\n}\n', "R3"),
    "rv_py_listen_close.py": ('def p():\n    s = socket.socket()\n    s.bind(("127.0.0.1", 0))\n    s.listen(1)\n    port = s.getsockname()[1]\n    s.close()\n    return port\n', "R4"),
    "rv_py_far.py": ('def p():\n    s = socket.socket()\n    s.bind(("", 0))\n    s.setsockopt(1, 2, 1)\n    a = 1\n    b = 2\n    port = s.getsockname()[1]\n    s.close()\n    return port\n', "R4"),
    "rv_js.ts": ("function freePort(): Promise<number> {\n  return new Promise((ok) => {\n    const srv = net.createServer();\n    srv.listen(0, () => {\n      const port = (srv.address() as AddressInfo).port;\n      srv.close(() => ok(port));\n    });\n  });\n}\n", "R5"),
    "rv_fixed.sh": ('MOCK_PORT="${MOCK_LLM_PORT:-18434}"\n', "R6"),
    "rv_fixed.yml": ("      - run: docker run -d -p 127.0.0.1:18090:8080 keycloak\n", "R6"),
    "rv_fixed_port.sh": ("PORT=31000\n", "R6"),
}
CLEAN = {
    "kept.rs": ('fn f() {\nlet listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();\nlet port = listener.local_addr().unwrap().port();\ntokio::spawn(async move { axum::serve(listener, app).await.unwrap() });\n}\n'),
    "pair.rs": ('fn f() {\nlet listener = TcpListener::bind("127.0.0.1:0").await.unwrap();\nlet addr = listener.local_addr().unwrap();\nlet w = TcpStream::connect(addr).await.unwrap();\n}\n'),
    "alloc.rs": ('fn f() {\nif std::net::TcpListener::bind(("127.0.0.1", p)).is_ok() {\n    return p;\n}\n}\n'),
    "dropped_other_fn.rs": ('fn f() {\n    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();\n    serve(l);\n}\n\nfn g() {\n    drop(l);\n}\n'),
    "stub.py": ('server = ThreadingHTTPServer(("127.0.0.1", 0), _Stub)\nport = server.server_address[1]\n'),
    "server.py": ('def serve():\n    s = socket.socket()\n    s.bind(("127.0.0.1", 0))\n    s.listen(1)\n    port = s.getsockname()[1]\n    conn, _ = s.accept()\n'),
    "server.ts": ("const srv = http.createServer(handler);\nsrv.listen(0, () => {\n  port = (srv.address() as AddressInfo).port;\n});\n"),
    "low.sh": ('PORT=15400\nGATEWAY="http://localhost:9050"\n# alloc_port uses 16000..32000\n'),
}


def write_tree(d, files):
    for name, body in files.items():
        with open(os.path.join(d, name), "w") as f:
            f.write(body)


def self_test():
    bad = []
    with tempfile.TemporaryDirectory() as d:
        bodies = {n: b for n, (b, _) in PLANTS.items()}
        write_tree(d, bodies)
        write_tree(d, CLEAN)
        found = scan(d, list(PLANTS) + list(CLEAN))
        named = {(p, rule) for p, _, rule, _, _ in found}
        bad += [f"{n}: planted {rule}, not named" for n, (_, rule) in PLANTS.items() if (n, rule) not in named]
        bad += [f"{p}: clean, but named {rule}" for p, _, rule, _, _ in found if p in CLEAN]
        # The baseline: a listed site passes and is counted; an unlisted one fails; a row with no site is stale.
        only = [f for f in found if f[0] in ("rv_fn_tail.rs", "rv_drop_far.rs")]
        new, held, stale = judge(only, {"rv_fn_tail.rs:f": "held", "gone.rs:f": "removed"})
        if [f[0] for f in held] != ["rv_fn_tail.rs"]:
            bad.append(f"baseline: the listed site was not held: {held}")
        if [f[0] for f in new] != ["rv_drop_far.rs"]:
            bad.append(f"baseline: the unlisted site did not fail: {new}")
        if stale != ["gone.rs:f"]:
            bad.append(f"baseline: the stale row was not named: {stale}")
    if bad:
        print("check-port-release self-test FAILED:\n  " + "\n  ".join(bad))
        return 1
    print(f"check-port-release self-test: {len(PLANTS)} planted shapes named, {len(CLEAN)} clean ones passed, "
          "the baseline holds a listed site, fails an unlisted one and names a stale row")
    return 0


def main():
    if "--self-test" in sys.argv[1:]:
        return self_test()
    baseline = read_baseline(BASELINE)
    new, held, stale = judge(scan(ROOT, tracked(ROOT)), baseline)
    rc = 0
    if new:
        print(f"check-port-release: {len(new)} site(s) release a port picked by binding to 0, or hard-code one in 16000..32000 (#897):")
        for path, line, rule, sym, text in new:
            print(f"  {path}:{line} [{rule}] ({path}:{sym}) {text}")
        print("Use test_util::alloc_port (tests/support/ports.rs without test-util), keep the bound socket, or move a\n"
              "hard-coded port below 16000; a deliberate site goes in scripts/port-release-baseline.txt with its reason.")
        rc = 1
    if stale:
        print("check-port-release: baseline rows that match no site (remove them):\n  " + "\n  ".join(stale))
        rc = 1
    if rc == 0:
        print(f"check-port-release: no new site; {len(held)} baselined in scripts/port-release-baseline.txt")
    return rc


if __name__ == "__main__":
    sys.exit(main())
