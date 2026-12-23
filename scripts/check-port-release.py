#!/usr/bin/env python3
"""No port picked by binding to port 0 and releasing it, no hard-coded harness port in 16000..32000 (#897), and no
example defaulting to a port in the OS ephemeral range (#1092).

The idiom binds `127.0.0.1:0`, reads the port the OS chose, releases the socket and has a node bind that number. The
number comes from the OS ephemeral range. Every other `bind(:0)` on the host is served from that range, and on Linux
every outbound connection's source port too. Between the release and the node's bind another socket can take it, and
the node's start fails with `AddrInUse`. It failed `tests/causal_closure.rs` in the v2.41.0 release gates, after the
wiki had recorded the idiom as gone from `tests/`. Use `test_util::alloc_port` (`tests/support/ports.rs` where
`test-util` is not enabled), or keep the bound socket and hand it over. A port that must refuse connects comes from
the refusing band (`test_util::refusing_port`, or `mycelium-core/src/writer.rs::refusing_port` in the core's own tests;
testing.md § Ports).

Shapes named. Each bind is read with the next six lines joined, so a rustfmt chain split over lines is seen:
  R1  Rust, the socket a temporary: a bind to port 0, then `.await`, `?`, `.unwrap()`, `.expect(…)` or
      `.unwrap_or*(…)`, then `.local_addr()`. That covers a function's or block's tail.
  R2  Rust, a socket named by `let` and bound to port 0, then any of: `drop(name)` before its function ends;
      `name.local_addr()…` as the tail expression of a block or function, on the same line or after it (the socket
      drops as the block ends); or `let p = name.local_addr()…port()` with `p` returned or the function's tail (the
      port is copied out and the socket drops at the function's end — the usual hand-written `free_port`).
  R3  Rust, sockets bound to port 0 whose ports are read by `.map(|l| l.local_addr()…)` (collected numbers; the
      sockets usually drop).
  R4  Python (also in a shell `python3 -c`), `.bind((host, 0))` with `getsockname` within six lines either side
      and no `accept(`, `serve_forever` or `HTTPServer` there. A listener that is closed releases its port too, so
      `listen(` is no exemption.
  R5  JavaScript or TypeScript, `.listen(0…)` with `.close(` within eight lines.
  R6  A port literal in 16000..32000 in a shell script, a workflow or a compose file (`PORT=…`, `port: …`, `:NNNNN`,
      `--port NNNNN`, `-p NNNNN`, and in `.yml`/`.yaml` a compose mapping `"NNNNN:8080"`). That band is
      `alloc_port`'s; a harness hard-codes ports below 16000.
  R7  The same band in a `.rs` file, in a port context (#904): `NodeId::new(host, N…)` and `SocketAddr::new(ip, N)`,
      read with the next four lines joined so a call rustfmt splits is seen; a port name given the number by `=` or
      as a struct field (`bind_port = N`, `let port: u16 = N + …`, `bind_port: N`, `http_port: Some(N)`). R7, as
      before, reads any name in which `port` (any case) starts the name or follows `_`, whatever follows it
      (`port`, `PORT2`, `bind_port`, and also `ports`, `portal`, `max_ports`); since #1094 also a camelCase `Port`
      after a name starting with a lowercase letter, again whatever follows (`gossipPort`, and also `maxPorts`,
      `supportPortal`, `reportPort`). Not read: `report`, `reportInterval`, `exportLimit`, a `Port` after an uppercase
      acronym (`HTTPPort`), an uppercase `PORT` after a lowercase letter (`httpPORT`) and a name starting with a
      capital (`GossipPort`). Also: a `u16` binding (`let base: u16 = N + pid % 400`); a line deriving it from
      `process::id()`; an address `127.0.0.1:N` / `localhost:N` in a string, or a literal formatted into
      `"…127.0.0.1:{}"`; an env default `("PORT_BASE", N)`; a tuple `("127.0.0.1", N)` or `(Ipv4Addr::…, N)`;
      `--port N`. Underscored literals (`20_000`) count, and so does a type suffix, attached or separated
      (`20000u16`, `20000_u16`; in `SocketAddr::new(ip, N)` a `u16` one; #1096), but not more digits after a `_`
      (`20000_000`, `20_000_000` are not band numbers). A port a test listens on comes from `alloc_port`; a ghost
      it dials from `test_util::refusing_port` (15700..15799); a `NodeId` that is only an identifier takes a literal
      in that refusing band, so a dial to it, should one ever happen, is refused.
  R8  A literal in Linux's ephemeral range, 32768..60999, used as a port in a `.rs` file under an `examples/`
      directory (#1092): a default on a line that names a port (`env::var("PORT")…unwrap_or(57500)`, also
      `unwrap_or(57500u16)`, `unwrap_or(57500_u16)` (any number of `_` before the suffix; #1096),
      `unwrap_or_else(|| 57500)` and `unwrap_or_else(|_| "57500".into())`),
      `const …PORT…: u16 = N`, or a `…port…` name given it (`bind_port = N`, `let gossip_port: u16 = N`,
      `bind_port: N`, `http_port: Some(N)`). "Names a port" means a `port` segment: `port`, `Port` or `PORT` with no
      letter before it and no letter after it, a digit or `_` allowed (`PORT`, `PORT2`, `port2`, `bind_port`,
      `BASE_PORT`, `PORT_N0`), or a camelCase `Port` after a lowercase letter or digit (`gossipPort`,
      `httpPortBase`; #1094). Not `report`, `REPORT`, `export`, `Export`, `transport`, `ports`, `maxPorts` or
      `portal` (R8 only; R7 reads the last three). Not read either: a `Port` after an uppercase acronym (`HTTPPort`,
      `TCPPort`) and an uppercase `PORT` after a lowercase letter (`httpPORT`); a default in a closure with a body
      block (`unwrap_or_else(|| { 57500 })`), cast (`unwrap_or(57500 as u16)`), built
      (`unwrap_or_else(|_| String::from("57500"))`) or computed (`unwrap_or(BASE + 1)`); review covers those. A `u16`
      const with a `PORT` segment is read as a port whatever follows it, `PORT_TIMEOUT_MS` included, and so is a
      port-named `let` or field of any type (`let port_count: usize = 40000`, `let max_port: u32 = 60999`): the gate
      reads names, not meanings.
      An example CI runs after the lib suites finds that range full of their source ports and TIME_WAIT sockets,
      so its start fails with `AddrInUse`. Unset, an example's port comes from `tests/support/ports.rs`. A demo
      whose port is a documented address (a container's seed, a peer list, a browser URL) is baselined with that
      reason. Not read: a shell, compose or Python example (`examples/chat/*.sh`); a string default
      (`env_or("MYCELIUM_PORT", "57000")`); a `NodeId::new(host, N + …)` identifier or any other computed port; and a
      literal in any other shape.
Bind-to-port-0 forms: the strings `"127.0.0.1:0"`, `"0.0.0.0:0"`, `"localhost:0"`, `"[::1]:0"`, `"[::]:0"`, `":0"`;
the tuples `("127.0.0.1", 0)` and likewise, `(Ipv4Addr::…, 0)`; `SocketAddr::from(([…], 0))`.

Not caught, stated: a socket moved into a function that drops it, a port read through a helper this script does not
know, an address built at run time, and a function whose end the scan cannot find (it stops at the next `fn`).
Not scanned at all: Python `socket.create_server((h, 0))`; TypeScript `listen({ port: 0 })`; a socket bound by
`.bind(addr)` where the zero address is a variable (`TcpSocket::bind(addr)` with no zero form on that line); port
literals in any file but `.sh`, `.yml`, `.yaml` (R6) and `.rs` (R7) — a Python, TypeScript or TOML harness port is
not read; and comments. R7 reads one line at a time (two calls excepted, above), so in Rust it misses: a band number
given as a bare argument (`start_node(20000)`), in an array (`[20000, 20001]`) or a range (`for p in 20000..20010`);
one held in a name with no `port` in it and no `u16` on its line; a `port:` field split from its value over lines;
a port computed at run time; and a cast (`SocketAddr::new(ip, 20000 as u16)`). Review covers those.

A site that holds or releases its socket deliberately is listed in `scripts/port-release-baseline.txt` as
`path:symbol:rule xN  # reason`: its enclosing function, the rule that names it and how many sites that key covers.
A key's site count rising fails (a second site added inside a baselined function is new, not covered), so does a
count falling or a row with no site, so the baseline neither grows silently nor outlives its sites. A site the scan
cannot attribute to a function with confidence (top level, a `static`'s initialiser, a function already closed above
it) has symbol `-`, and a `-` row is refused: such a site is fixed, not baselined. `--self-test` plants each shape
and each baseline failure mode in a scratch tree and expects each to be named.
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
FN_START = re.compile(r"^\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?(?:default\s+)?(?:const\s+)?(?:async\s+)?"
                      r"(?:unsafe\s+)?(?:extern\s+\"[^\"]*\"\s+)?fn\s+(\w+)")
STRINGS = re.compile(r'"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])\'')
TEST_ATTR = re.compile(r"^\s*#\[(?:tokio::)?test\b")
# The last `let` before the bind, on its line or the one above (rustfmt splits `let l =` from a long call).
LET_NAME = re.compile(r"(?s).*\blet\s+(?:mut\s+)?([A-Za-z_]\w*)\s*(?::[^=;]+)?=\s*[^;]*$")
PY_BIND = re.compile(r"""\.bind\(\(\s*["'](?:127\.0\.0\.1|0\.0\.0\.0|localhost|::1|::|)["']\s*,\s*0\s*\)\)""")
JS_LISTEN0 = re.compile(r"\.listen\(\s*0\b")
# A compose port mapping, the host port before the colon: `"18500:8080"`, `- 18500:8080`.
COMPOSE = re.compile(r"(?:^|[\s\"'\[,])(1[6-9]\d{3}|2\d{4}|3[01]\d{3}):\d{1,5}(?!\d)")
# R7: a literal in 16000..32000 (underscores allowed) in a Rust port context.
BAND = r"(?<![\w.])(1[6-9]_?\d{3}|2\d_?\d{3}|3[01]_?\d{3})(?!\d|_\d)"  # a type suffix may follow: `20000_u16`
ADDR = r"(?:127\.0\.0\.1|0\.0\.0\.0|localhost|\[::1?\])"
# A name with `port` as a word in it (`port`, `bind_port`, `PORT_BASE`, `PORT2`, camelCase `gossipPort`; not `report`
# or `reportInterval`).
PORT_NAME = r"\b(?:\w*_|[a-z]\w*(?=Port))?(?i:port)\w*"
# Read over the call's line and the next RS_JOIN, so a call rustfmt splits over lines is seen; a match counts on the
# line the call starts on.
RS_JOIN = 4
RS_PORT_JOINED = [re.compile(p) for p in (
    r"NodeId::new\(\s*(?:\"[^\"]*\"|[^,()\"]*(?:\([^()]*\))?[^,()\"]*)\s*,\s*" + BAND,
    r"SocketAddr(?:V4|V6)?::new\(\s*(?:[^;()]|\([^;()]*\))*?,\s*" + BAND + r"(?:_*u16)?\s*,?\s*\)",
)]
RS_PORT = [re.compile(p) for p in (
    PORT_NAME + r"\s*(?:(?::\s*[\w:<>]+\s*)?=|:)\s*(?:Some\(\s*)?" + BAND,
    r"\b(?:let|const|static)\s+(?:mut\s+)?\w+\s*:\s*u16\s*=\s*[^;]*?" + BAND,
    r"process::id\(\).*?" + BAND,
    BAND + r"[^;]*?process::id\(\)",
    ADDR + r":" + BAND,
    ADDR + r":\{[^}]*\}[^\"]*\"[^;]*?" + BAND,
    PORT_NAME + r"\"\s*,\s*" + BAND,
    r"\(\s*(?:\"" + HOSTS + r"\"|(?:std::net::)?(?:Ipv4Addr|Ipv6Addr|IpAddr)::\w+)\s*,\s*" + BAND,
    r"--port(?:[= ]|\"\s*,\s*\")" + BAND,
)]
# R8: a 5-digit literal (the range is checked numerically) in an example's port context.
EPH = r"(?<![\w.])(\d{2}_?\d{3})(?!\d|_\d)"  # a type suffix may follow: `57500_u16`
EPH_LO, EPH_HI = 32768, 60999
# `port` as a segment of a name: `PORT`, `Port` or `port` with no letter before it and no letter after it (a digit or
# `_` may follow: `PORT2`, `port2`, `bind_port`, `BASE_PORT`, `PORT_N0`), or a camelCase `Port` after a lowercase letter
# or digit with no lowercase letter after it (`gossipPort`, `httpPortBase`); not `report`, `REPORT`, `Export`,
# `transport`, `ports`, `PORTS`, `maxPorts` or `portal`. (#1094: the old lookarounds refused every alphanumeric on
# either side, so a digit after `port` and a letter of either case before it both escaped.)
PORT_SEG = r"(?:(?<![A-Za-z])(?:PORT(?![A-Za-z])|[Pp]ort(?![a-z]))|(?<=[a-z0-9])Port(?![a-z]))"
PORT_WORD = r"\b\w*" + PORT_SEG + r"\w*"
RS_EPH = [re.compile(p) for p in (
    # `unwrap_or(N)`, `unwrap_or(Nu16)`, `unwrap_or(N_u16)`, `unwrap_or(N__u16)`, `unwrap_or_else(|| N)`,
    # `unwrap_or_else(|_| "N".into())`
    PORT_SEG + r"[^;]*?\.unwrap_or(?:_else)?\(\s*(?:\|[^|]*\|\s*)?\"?" + EPH
    + r"(?:_*u16)?\"?\s*(?:\)|\.(?:into|to_string|to_owned)\(\))",
    r"\b(?:const|static)\s+" + PORT_WORD + r"\s*:\s*u16\s*=\s*" + EPH,
    PORT_WORD + r"\s*(?:(?::\s*[\w:<>]+\s*)?=|:)\s*(?:Some\(\s*)?" + EPH,
)]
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


def contains(lines, j, i):
    """Does the body of the `fn` declared on line j still enclose line i? Braces counted outside string literals."""
    depth, opened = 0, False
    for k in range(j, i + 1):
        for ch in STRINGS.sub('""', lines[k].split("//")[0] if "//" in lines[k] and '"' not in lines[k] else lines[k]):
            if ch == "{":
                depth, opened = depth + 1, True
            elif ch == "}":
                depth -= 1
                if opened and depth == 0:
                    return False
            elif ch == ";" and not opened:
                return False  # a declaration with no body
    return opened or depth > 0


def enclosing(lines, i, kind):
    if kind == "rs":
        # The nearest fn whose body still encloses the site; none (top level, a static's initialiser, a function closed
        # above the site) is `-`, so the site cannot inherit a baselined row of the function before it.
        for j in range(i, max(-1, i - 3000), -1):
            m = FN_START.match(lines[j])
            if m and contains(lines, j, i):
                return m.group(1)
        return "-"
    for j in range(i, -1, -1):
        line = lines[j]
        if kind == "py":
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
            rest = joined[after_call:] + "\n" + "\n".join(lines[i + WINDOW + 1:i + WINDOW + 2])
            # `name.local_addr()…` as a block's or fn's tail, on the bind's line (`{ let l = …; l.local_addr()… }`) or after.
            tail = re.search(r"[;\n]\s*" + name + r"\s*\.\s*local_addr\(\)[^;{}]*\}", rest)
            # The port copied out and returned (or the fn's tail) while the socket drops at the fn's end.
            copied = re.search(r"\blet\s+(?:mut\s+)?(\w+)\s*(?::[^=;]+)?=\s*" + name + r"\s*\.\s*local_addr\(\)[^;]*\.port\(\)", body)
            # …and only when the socket is never mentioned again (not moved into a task, a server or a caller).
            if copied and re.search(r"\b" + name + r"\b", body[:copied.start()] + body[copied.end():]):
                copied = None
            if copied:
                q = re.escape(copied.group(1))
                copied = re.search(r"(?m)\breturn\s+(?:Ok\(|Some\()?" + q + r"\b|^\s*(?:Ok\(|Some\()?" + q + r"\)?\s*\n\s*\}", body + "\n" + (lines[end] if end < len(lines) else ""))
            if re.search(r"\bdrop\(\s*" + name + r"\s*\)", body) or tail or copied:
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
        ports = [m.group(1) for m in FIXED.finditer(line)]
        if path.endswith((".yml", ".yaml")):
            ports += [m.group(1) for m in COMPOSE.finditer(line) if m.group(1) not in ports]
        for port in ports:
            found.append((path, i + 1, "R6", "port:" + port, line.strip()))
    return found


def code_part(line):
    """The line up to a `//` comment that is not inside a string literal."""
    spans = [m.span() for m in STRINGS.finditer(line)]
    for m in re.finditer(r"//", line):
        if not any(a <= m.start() < b for a, b in spans):
            return line[:m.start()]
    return line


def scan_rust_fixed(path, lines):
    found = []
    codes = [code_part(line) for line in lines]
    for i, line in enumerate(lines):
        code = codes[i]
        joined = " ".join(codes[i:i + RS_JOIN + 1])
        ports = []
        hits = [m for rx in RS_PORT for m in rx.finditer(code)]
        hits += [m for rx in RS_PORT_JOINED for m in rx.finditer(joined) if m.start() < len(code)]
        for m in hits:
            if m.group(m.lastindex) not in ports:
                ports.append(m.group(m.lastindex))
        for port in ports:
            found.append((path, i + 1, "R7", "port:" + port.replace("_", ""), line.strip()))
    return found


def is_example(path):
    return path.startswith("examples/") or "/examples/" in path


def scan_example_ports(path, lines):
    found = []
    for i, line in enumerate(lines):
        code = code_part(line)
        ports = []
        for rx in RS_EPH:
            for m in rx.finditer(code):
                n = m.group(m.lastindex).replace("_", "")
                if EPH_LO <= int(n) <= EPH_HI and n not in ports:
                    ports.append(n)
        for port in ports:
            found.append((path, i + 1, "R8", "port:" + port, line.strip()))
    return found


def scan_text(path, text):
    lines = text.splitlines()
    found = []
    if path.endswith(".rs"):
        found += scan_rust(path, lines)
        found += scan_rust_fixed(path, lines)
        if is_example(path):
            found += scan_example_ports(path, lines)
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


ROW = re.compile(r"^(\S+):([^:\s]+):(R\d)\s+x(\d+)\s*#\s*(\S.*)$")


def parse_baseline(lines, where="baseline"):
    """{"path:symbol:rule": count}. A malformed row, a row without a reason and a `-` row are refused."""
    rows = {}
    for n, raw in enumerate(lines, 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        m = ROW.match(line)
        if not m:
            raise SystemExit(f"{where}:{n}: a row is `path:symbol:rule xN  # reason`: {line}")
        path, sym, rule, count, _ = m.groups()
        if sym == "-":
            raise SystemExit(f"{where}:{n}: a site with no enclosing function (`-`) cannot be baselined; fix it: {line}")
        rows[f"{path}:{sym}:{rule}"] = int(count)
    return rows


def read_baseline(path):
    if not os.path.exists(path):
        return {}
    with open(path, encoding="utf-8") as f:
        return parse_baseline(f.read().splitlines(), path)


def judge(found, baseline):
    """(new findings, baselined findings, problems with the baseline's rows)."""
    by_key = {}
    for f in found:
        by_key.setdefault(f"{f[0]}:{f[3]}:{f[2]}", []).append(f)
    new, held, problems = [], [], []
    for key, sites in by_key.items():
        allowed = baseline.get(key)
        if allowed is None:
            new += sites
        elif len(sites) > allowed:
            new += sites
            problems.append(f"{key}: x{allowed} in the baseline, {len(sites)} sites now (a new site inside a baselined function)")
        else:
            held += sites
    for key, allowed in sorted(baseline.items()):
        have = len(by_key.get(key, []))
        if have < allowed:
            problems.append(f"{key}: x{allowed} in the baseline, {have} sites now (lower the count or remove the row)")
    return new, held, problems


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
    # #901's review, round 2
    "rv2_copied.rs": ('fn free_port() -> u16 {\n    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();\n    let p = l.local_addr().unwrap().port();\n    p\n}\n', "R2"),
    "rv2_copied_return.rs": ('fn free_port() -> u16 {\n    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();\n    let p = l.local_addr().unwrap().port();\n    return p;\n}\n', "R2"),
    "rv2_one_line_block.rs": ('fn f() {\n    let p = { let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); l.local_addr().unwrap().port() };\n    use_port(p);\n}\n', "R2"),
    "rv2_compose.yml": ('services:\n  node:\n    ports:\n      - "18500:8080"\n', "R6"),
    # #904: a port literal in alloc_port's band in Rust (each was on main when R7 landed, in one of these shapes)
    "r7_nodeid.rs": ('fn f() {\n    let ghost = NodeId::new("127.0.0.1", 19993).unwrap();\n}\n', "R7"),
    "r7_nodeid_sum.rs": ('fn f() {\n    let peers: Vec<NodeId> = (0..40).map(|i| NodeId::new("127.0.0.1", 20_000 + i).unwrap()).collect();\n}\n', "R7"),
    "r7_bind_port.rs": ('fn f() {\n    let mut cfg = GossipConfig::default(); cfg.bind_port = 21400;\n}\n', "R7"),
    "r7_http_port.rs": ('fn f() {\n    cfg.http_port = Some(24_001);\n}\n', "R7"),
    "r7_pid_base.rs": ('fn f() {\n    let base: u16 = 27400 + (std::process::id() % 400) as u16 * 3;\n}\n', "R7"),
    "r7_pid_port.rs": ('fn f() {\n    let p = (std::process::id() % 400) as u16 + 21400;\n}\n', "R7"),
    "r7_format.rs": ('fn f() {\n    assert!(a.kv().set(format!("grp/workers/127.0.0.1:{}", 26200 + i), "1"));\n}\n', "R7"),
    "r7_url.rs": ('fn f() {\n    let url = "http://127.0.0.1:19577/health";\n}\n', "R7"),
    "r7_env.rs": ('fn f() {\n    let port_base: u16 = envu("PORT_BASE", 29400) as u16;\n}\n', "R7"),
    "r7_tuple.rs": ('fn f() {\n    let l = std::net::TcpListener::bind(("127.0.0.1", 18_080)).unwrap();\n}\n', "R7"),
    "r7_ipv4.rs": ('fn f() {\n    let a = SocketAddr::from((Ipv4Addr::LOCALHOST, 30001));\n}\n', "R7"),
    "r7_cli.rs": ('fn f() {\n    cmd.args(["--port", "17000"]);\n}\n', "R7"),
    # #914's review: forms the first R7 missed, and one plant per pattern that no other pattern matches (so deleting
    # any one pattern fails this self-test)
    "r7_struct_bind_port.rs": ('fn f() {\n    let cfg = GossipConfig { bind_port: 21_000, ..Default::default() };\n}\n', "R7"),
    "r7_struct_http_port.rs": ('fn f() {\n    let cfg = GossipConfig { http_port: Some(24_001), ..Default::default() };\n}\n', "R7"),
    "r7_nodeid_host.rs": ('fn f() {\n    let n = NodeId::new("10.0.0.5", 20000).unwrap();\n}\n', "R7"),
    "r7_nodeid_var.rs": ('fn f() {\n    let n = NodeId::new(host, 20000).unwrap();\n}\n', "R7"),
    "r7_nodeid_split.rs": ('fn f() {\n    let n = NodeId::new(\n        &host,\n        20_500,\n    )\n    .unwrap();\n}\n', "R7"),
    "r7_socketaddr_new.rs": ('fn f() {\n    let a = SocketAddr::new(ip, 20000);\n}\n', "R7"),
    "r7_u16_only.rs": ('fn f() {\n    let p: u16 = foo(20000);\n}\n', "R7"),
    "r7_band_then_pid.rs": ('fn f() {\n    let p = 21400 + std::process::id() as u16 % 400;\n}\n', "R7"),
    "r7_env_only.rs": ('fn f() {\n    let b = env_or("PORT_BASE", 29400);\n}\n', "R7"),
    # #1092: an example's default port in the ephemeral range (the first is identity_one_record's on main)
    "examples/r8_unwrap_or.rs": ('fn main() {\n    let base: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(57500);\n}\n', "R8"),
    "examples/r8_const.rs": ('const BASE_PORT: u16 = 57_600;\nfn main() {}\n', "R8"),
    "examples/r8_bind_port.rs": ('fn main() {\n    cfg.bind_port = 40000;\n}\n', "R8"),
    # #1093's review, round 2: `PORT` a whole segment of a `u16` const is read as a port whatever follows it; the gate
    # reads names, not meanings (`PORT_N0` and `PORT_SPARE0` are ports), so a timeout named this way is renamed or
    # baselined with its reason
    "examples/r8_port_timeout.rs": ('const PORT_TIMEOUT_MS: u16 = 40000;\nfn main() {}\n', "R8"),
    "coop/examples/r8_http_port.rs": ('fn main() {\n    let c = Cfg { http_port: Some(60999), ..Default::default() };\n}\n', "R8"),
    # #1094: a digit after `port` and a camelCase `…Port` name each escaped R8 (one plant per R8 pattern and form)
    "examples/r8_port_digit_const.rs": ('const PORT2: u16 = 57001;\nfn main() {}\n', "R8"),
    "examples/r8_port_digit_unwrap.rs": ('fn main() {\n    let port2: u16 = env.unwrap_or(57001);\n}\n', "R8"),
    "examples/r8_camel_unwrap.rs": ('fn main() {\n    let gossipPort = x.unwrap_or(57000);\n}\n', "R8"),
    "examples/r8_camel_field.rs": ('fn main() {\n    cfg.httpPortBase = 40000;\n}\n', "R8"),
    # #1095's review: a typed `let`, a suffixed literal and an `unwrap_or_else` default each escaped R8
    "examples/r8_typed_let.rs": ('fn main() {\n    let gossip_port: u16 = 57500;\n}\n', "R8"),
    "examples/r8_unwrap_or_suffix.rs": ('fn main() {\n    let p = env_port.unwrap_or(57500u16);\n}\n', "R8"),
    "examples/r8_unwrap_or_underscore_suffix.rs": ('fn main() {\n    let p = env_port.unwrap_or(57500_u16);\n}\n', "R8"),
    "examples/r8_unwrap_or_double_underscore.rs": ('fn main() {\n    let p = env_port.unwrap_or(57500__u16);\n}\n', "R8"),
    "examples/r8_unwrap_or_else.rs":('fn main() {\n    let p = env_port.unwrap_or_else(|| 57500);\n}\n', "R8"),
    "examples/r8_unwrap_or_else_str.rs": ('fn main() {\n    let p: String = env::var("PORT").unwrap_or_else(|_| "57500".into());\n}\n', "R8"),
    # #1094: R7's sibling matcher missed a camelCase `…Port` name too
    "r7_camel_port.rs": ('fn f() {\n    let gossipPort = 20000;\n}\n', "R7"),
    # #1096: a separated type suffix escaped every R7 pattern, and any suffix escaped `SocketAddr::new(ip, N)`
    "src/r7_suffix_underscore.rs": ('fn f() {\n    cfg.bind_port = 20000_u16;\n}\n', "R7"),
    "r7_socketaddr_suffix.rs": ('fn f() {\n    let a = SocketAddr::new(ip, 20000u16);\n}\n', "R7"),
    "r7_socketaddr_underscore_suffix.rs": ('fn f() {\n    let a = SocketAddr::new(ip, 20_000_u16);\n}\n', "R7"),
    "r7_socketaddr_double_underscore_suffix.rs": ('fn f() {\n    let a = SocketAddr::new(ip, 20000__u16);\n}\n', "R7"),
    "rv2_attr_fn.rs": ('#[tokio::test] async fn x() {\n    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();\n    l.local_addr().unwrap().port()\n}\n', "R2"),
}
# Attribution: (file, body, expected symbol of its one site).
ATTRIBUTION = {
    "at_attr.rs": ('#[tokio::test] async fn same_line_attr() {\n    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();\n    drop(l);\n}\n', "same_line_attr"),
    "at_pub_const.rs": ('pub(crate) const unsafe fn qualified() -> u16 {\n    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()\n}\n', "qualified"),
    "at_static.rs": ('fn before() {\n    let x = 1;\n}\n\nstatic PORT: LazyLock<u16> = LazyLock::new(|| {\n    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()\n});\n', "-"),
    "at_mod.rs": ('fn before() {\n    let x = "{";\n}\nmod m {\n    const P: fn() -> u16 = || std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();\n}\n', "-"),
}
CLEAN = {
    "kept.rs": ('fn f() {\nlet listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();\nlet port = listener.local_addr().unwrap().port();\ntokio::spawn(async move { axum::serve(listener, app).await.unwrap() });\n}\n'),
    "pair.rs": ('fn f() {\nlet listener = TcpListener::bind("127.0.0.1:0").await.unwrap();\nlet addr = listener.local_addr().unwrap();\nlet w = TcpStream::connect(addr).await.unwrap();\n}\n'),
    "alloc.rs": ('fn f() {\nif std::net::TcpListener::bind(("127.0.0.1", p)).is_ok() {\n    return p;\n}\n}\n'),
    "dropped_other_fn.rs": ('fn f() {\n    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();\n    serve(l);\n}\n\nfn g() {\n    drop(l);\n}\n'),
    "stub.py": ('server = ThreadingHTTPServer(("127.0.0.1", 0), _Stub)\nport = server.server_address[1]\n'),
    "server.py": ('def serve():\n    s = socket.socket()\n    s.bind(("127.0.0.1", 0))\n    s.listen(1)\n    port = s.getsockname()[1]\n    conn, _ = s.accept()\n'),
    "server.ts": ("const srv = http.createServer(handler);\nsrv.listen(0, () => {\n  port = (srv.address() as AddressInfo).port;\n});\n"),
    "served.rs": ('async fn body_server() -> u16 {\n    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();\n    let port = listener.local_addr().unwrap().port();\n    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });\n    port\n}\n'),
    "rs_not_ports.rs": ('fn f() {\n    let mut buf = vec![0u8; 16384];\n    let (agent, port) = plain_gateway(30_000, 2).await;\n'
                        '    poll_until(|| done(), 20_000).await;\n    const SPAN: u32 = 16_000; // 16000..32000, below 32768\n'
                        '    let ghost = NodeId::new("127.0.0.1", 15_700 + i).unwrap();\n    let url = "http://127.0.0.1:9050";\n'
                        '    // NodeId::new("127.0.0.1", 19993) in a comment\n    let p = alloc_port(); cfg.bind_port = p;\n'
                        '    let s = Settings { report_interval: 20_000, port: alloc_port(), ..Default::default() };\n'
                        '    let n = NodeId::new(\n        "127.0.0.1",\n        p,\n    );\n    let t = timeout(\n        20_000,\n    );\n}\n'
                        'fn g(port: u16, http_port: Option<u16>) {}\n'),
    # #914's review: a joined read must stop at the call's closing paren
    "rs_socketaddr_then_call.rs": ('fn f() {\n    let v = vec![\n        SocketAddr::new(ip, p),\n        wait(x, 20_000),\n    ];\n}\n'),
    # #1092: the plant above with its literal removed; numbers that are not ports, or outside the range; not an example
    "examples/r8_clean.rs": ('fn main() {\n    let base: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or_else(ports::alloc_port);\n'
                             '    let t = timeout_ms.unwrap_or(40000);\n    const HTTP_PORT: u16 = 8090;\n    cfg.bind_port = 32767;\n'
                             '    let p = env_port.unwrap_or(61000);\n    // unwrap_or(57500) on PORT, in a comment\n'
                             # #1095's review: the widened routes, with no port name or a number outside the range
                             '    let t = timeout_ms.unwrap_or_else(|| 40000);\n    let n: u32 = 40000;\n'
                             '    let q = env_port.unwrap_or(61000u16);\n    let r = env_port.unwrap_or_else(|_| "8090".into());\n}\n'),
    # #1093's review, round 2: `port` inside another word, or `ports`, is not a port name
    "examples/r8_not_port_words.rs": ('fn main() {\n    let every = cfg.report_interval.unwrap_or(40000);\n'
                                      '    let retries: u32 = std::env::var("RETRIES").ok().and_then(|v| v.parse().ok()).unwrap_or(40000);\n'
                                      '    let limit = cfg.export_limit.unwrap_or(50000);\n    let buf = opts.transport_buf.unwrap_or(40960);\n'
                                      '    cfg.max_ports = 40000;\n'
                                      # #1094: a plural, a longer word, and `port` inside an uppercase or capitalised word
                                      '    const BASE_PORTS: u16 = 40000;\n    let p = cfg.portal.unwrap_or(40000);\n'
                                      '    let x = REPORT.unwrap_or(40000);\n    let y = Export.unwrap_or(40000);\n'
                                      '    cfg.maxPorts = 40000;\n}\n'),
    # #1094: R7's camelCase reading does not take `port` inside another word
    "rs_not_camel_ports.rs": ('fn f() {\n    cfg.reportInterval = 20000;\n    cfg.exportLimit = 20000;\n}\n'),
    # #1096: a suffix may follow a band number, more digits may not (`_` then a digit continues the number)
    "src/rs_not_band_numbers.rs": ('fn f() {\n    cfg.bind_port = 20000_000;\n    cfg.bind_port = 1_000_000;\n'
                                   '    cfg.bind_port = 20_000_000;\n    let a = SocketAddr::new(ip, 20000_000);\n}\n'),
    "src/r8_not_an_example.rs": ('fn f() {\n    let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(57500);\n}\n'),
    "low.sh": ('PORT=15400\nGATEWAY="http://localhost:9050"\n# alloc_port uses 16000..32000\n'),
}


def write_tree(d, files):
    for name, body in files.items():
        os.makedirs(os.path.dirname(os.path.join(d, name)), exist_ok=True)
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
        write_tree(d, {n: b for n, (b, _) in ATTRIBUTION.items()})
        for n, (_, want) in ATTRIBUTION.items():
            got = [f[3] for f in scan(d, [n])]
            if got != [want]:
                bad.append(f"{n}: attributed to {got}, expected [{want!r}]")
        # The baseline: a listed site passes; an unlisted one fails; a row with no site fails; a second site inside a
        # baselined function fails; a `-` row is refused.
        only = [f for f in found if f[0] in ("rv_fn_tail.rs", "rv_drop_far.rs")]
        new, held, problems = judge(only, {"rv_fn_tail.rs:f:R2": 1, "gone.rs:f:R2": 1})
        if [f[0] for f in held] != ["rv_fn_tail.rs"]:
            bad.append(f"baseline: the listed site was not held: {held}")
        if [f[0] for f in new] != ["rv_drop_far.rs"]:
            bad.append(f"baseline: the unlisted site did not fail: {new}")
        if not any(p.startswith("gone.rs:f:R2") for p in problems):
            bad.append(f"baseline: the row with no site was not named: {problems}")
        second = 'fn f() -> u16 {\n    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();\n    let b = std::net::TcpListener::bind("127.0.0.1:0").unwrap();\n    drop(b);\n    l.local_addr().unwrap().port()\n}\n'
        write_tree(d, {"two_in_one.rs": second})
        new, _, problems = judge(scan(d, ["two_in_one.rs"]), {"two_in_one.rs:f:R2": 1})
        if len(new) != 2 or not any("a new site inside a baselined function" in p for p in problems):
            bad.append(f"baseline: a second site inside a baselined function did not fail: {new} {problems}")
        try:
            parse_baseline(["x.rs:-:R1 x1  # top level"])
            bad.append("baseline: a `-` row was accepted")
        except SystemExit:
            pass
    if bad:
        print("check-port-release self-test FAILED:\n  " + "\n  ".join(bad))
        return 1
    print(f"check-port-release self-test: {len(PLANTS)} planted shapes named, {len(CLEAN)} clean ones passed, "
          f"{len(ATTRIBUTION)} attributions right; the baseline holds a listed site and fails an unlisted one, a row "
          "with no site, a second site in a baselined function and a `-` row")
    return 0


def main():
    if "--self-test" in sys.argv[1:]:
        return self_test()
    baseline = read_baseline(BASELINE)
    new, held, problems = judge(scan(ROOT, tracked(ROOT)), baseline)
    rc = 0
    if new:
        print(f"check-port-release: {len(new)} site(s) release a port picked by binding to 0, hard-code one in 16000..32000 (#897),\n"
              f"or default an example's port into the ephemeral range 32768..60999 (#1092):")
        for path, line, rule, sym, text in new:
            print(f"  {path}:{line} [{rule}] ({path}:{sym}:{rule}) {text}")
        print("Use test_util::alloc_port (tests/support/ports.rs without test-util), keep the bound socket, or move a\n"
              "hard-coded port below 16000: a ghost a test dials comes from test_util::refusing_port, and a NodeId that is\n"
              "only an identifier takes a number in the refusing band 15700..15799. An example's default port comes from\n"
              "tests/support/ports.rs when its port variable is unset. A deliberate site goes in\n"
              "scripts/port-release-baseline.txt with its reason.")
        rc = 1
    if problems:
        print("check-port-release: the baseline does not match the sites:\n  " + "\n  ".join(problems))
        rc = 1
    if rc == 0:
        print(f"check-port-release: no new site; {len(held)} baselined in scripts/port-release-baseline.txt")
    return rc


if __name__ == "__main__":
    sys.exit(main())
