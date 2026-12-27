#!/usr/bin/env python3
"""A recorded loop looks at its stop first (#1107).

A replay stops a node's loops where the recording did: shutdown records two fences, and a loop takes no wait after the second.
That holds only for a loop that writes `select! { biased; stop, wait, ... }`. Unbiased, or with the wait before the stop, a loop can
take one more wait after the signal, on a race that no recording keeps (`mycelium-core/src/sim_seam.rs`, the fence's section).

This reads every `select!` and `select_biased!` with a recorded wait in an arm (`sleep_ms(`, a `Deadline`'s `.unless(`,
`.tick()` or `.step()` in a file that makes a recorded ticker, or a variable bound to one) in the library and its companion crates, test code left out, and fails on
  - a wait that races a stop unless the select is `biased` and the stop's arm comes before the wait's;
  - a wait that races something else, or a ticker awaited outside a `select!`, unless `scripts/stop-races-baseline.txt` has its
    site, with how many of them the function has and what they race.
A baseline line whose site is gone, or has another number, fails too.

What it cannot see: a recorded ticker made in another file than it is awaited in, a stop it does not know by name (it knows `STOP` below), a wait behind a function of another name, and a loop
that sleeps in its body: such a wait is part of the pass, which ends before the loop looks at its stop.

Usage: check-stop-races.py [--self-test]
"""
import re, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BASELINE = ROOT / "scripts/stop-races-baseline.txt"
CRATES = ("src", "mycelium-*/src")
WAIT = re.compile(r"\bsleep_ms\(|\.unless\(")
TICK = re.compile(r"\.tick\(\)|\.step\(\)")
TICKER = re.compile(r"\binterval_ms\(|\bsleep_grid_ms\(")  # a recorded one; tokio's own interval is in no recording
BOUND = re.compile(r"let\s+(?:mut\s+)?(\w+)\s*=\s*(?:Box::pin\()?(?:\w+::)*sleep_ms\(")
STOP = re.compile(r"shutdown|\bsrx\b|stop_rx|\bleaving\(\)")


def blank(text):
    """Comments and string contents blanked, byte positions and lines kept; string text survives in the second answer."""
    out, i, n = list(text), 0, len(text)
    def wipe(a, b):
        for k in range(a, min(b, n)):
            if out[k] != "\n": out[k] = " "
    while i < n:
        if text.startswith("//", i):
            j = text.find("\n", i); j = n if j < 0 else j; wipe(i, j); i = j
        elif text.startswith("/*", i):
            j = text.find("*/", i); j = n if j < 0 else j + 2; wipe(i, j); i = j
        elif m := re.compile(r'b?r(#*)"').match(text, i):
            j = text.find('"' + m[1], m.end()); j = n if j < 0 else j; wipe(m.end(), j); i = j + 1 + len(m[1])
        elif text[i] == '"':
            j = i + 1
            while j < n and text[j] != '"': j += 2 if text[j] == "\\" else 1
            wipe(i + 1, j); i = j + 1
        elif m := re.compile(r"'(?:\\.[^']*|[^\\'])'").match(text, i):
            wipe(i + 1, m.end() - 1); i = m.end()
        else: i += 1
    return "".join(out)


def close(code, at):
    """The index past the brace that closes the one at `at`."""
    depth = 0
    for k in range(at, len(code)):
        depth += (code[k] in "{([") - (code[k] in "})]")
        if depth == 0: return k + 1
    return len(code)


def without_tests(code):
    out = code
    for m in re.finditer(r"#\[cfg\((?:all\()?test\b[^\]]*\]", code):
        k = m.end()
        while k < len(code) and code[k] not in "{;": k += 1
        end = close(code, k) if k < len(code) and code[k] == "{" else k + 1
        out = out[:m.start()] + re.sub(r"[^\n]", " ", out[m.start():end]) + out[end:]
    return out


def arms(body):
    """The text of each arm before its `=>`, the arms' own bodies left out."""
    heads, k, start = [], 0, 0
    while k < len(body):
        if body[k] in "{([": k = close(body, k); continue
        if body.startswith("=>", k):
            heads.append(body[start:k]); k += 2
            while k < len(body) and body[k].isspace(): k += 1
            if k < len(body) and body[k] == "{": k = close(body, k)
            else:
                while k < len(body) and body[k] not in ",":
                    k = close(body, k) if body[k] in "{([" else k + 1
            start = k; continue
        k += 1
    return heads


def sites(path, text):
    """(line, site name, problem or None) for every recorded wait in a select, and every ticker awaited outside one."""
    code = without_tests(blank(text))
    line = lambda at: code.count("\n", 0, at) + 1
    # A site is named by its function, which outlives line numbers.
    fns = [(m.start(), m[1]) for m in re.finditer(r"\bfn\s+(\w+)", code)]
    inside = lambda at: next((n for s, n in reversed(fns) if s < at), "?")
    recorded = TICKER.search(code)
    found, spans = [], []
    for m in re.finditer(r"\bselect(_biased)?!\s*\{", code):
        end = close(code, m.end() - 1); body = code[m.end():end - 1]; spans.append((m.start(), end))
        bound = BOUND.findall(code[max(0, m.start() - 1500):m.start()])
        heads = [re.sub(r"^\s*,?\s*(biased\s*;)?", "", h) for h in arms(body)]
        is_wait = lambda h: WAIT.search(h) or (recorded and TICK.search(h)) or any(re.search(rf"=\s*&mut\s+{b}\b|=\s*{b}\b", h) for b in bound)
        waits = [i for i, h in enumerate(heads) if is_wait(h)]
        stops = [i for i, h in enumerate(heads) if STOP.search(h) and i not in waits]
        if not waits: continue
        site = f"{path}::{inside(m.start())}"
        if not stops: found.append((line(m.start()), site, "races"))
        elif not (m[1] or re.match(r"\s*biased\s*;", body)) or min(stops) > min(waits): found.append((line(m.start()), site, "order"))
        else: found.append((line(m.start()), site, None))
    for m in re.finditer(r"\.tick\(\)\s*\.await", code):
        if recorded and not any(a < m.start() < b for a, b in spans): found.append((line(m.start()), f"{path}::{inside(m.start())}", "races"))
    return found


def check(files, baseline):
    bad, used, good = [], {}, 0
    for path, text in files:
        for at, site, problem in sites(path, text):
            if problem == "order":
                bad.append(f"{path}:{at}: a recorded wait races a stop, and the stop is not looked at first: `biased;`, then the stop's arm")
            elif problem == "races": used.setdefault(site, []).append(at); good += 1
            else: good += 1
    for site, lines in used.items():
        known = baseline.get(site, (0, ""))[0]
        if len(lines) != known:
            bad.append(f"{site}: {len(lines)} recorded waits that race no stop this check knows (lines {', '.join(map(str, lines))}), {known} listed. "
                       f"A loop needs its stop, first; otherwise write\n    {site} | {len(lines)} | what they race\n  in {BASELINE.relative_to(ROOT)}")
    bad += [f"{BASELINE.relative_to(ROOT)}: no such site any more: {s}" for s in baseline if s not in used]
    return bad, good


def self_test():
    made = "fn t() { interval_ms(s, 5, m); }\n"
    head = made + "async fn f() { loop { tokio::select! {"
    good = {"stop first": head + " biased;\n _ = shutdown.wait_for(|v| *v) => break,\n _ = t.tick() => {} } } }",
            "work between": head + " biased; _ = await_shutdown(&mut s) => return, r = rx.recv() => { go(r) } _ = t.tick() => {} } } }",
            "select_biased": head.replace("tokio::select!", "select_biased!") + " _ = shutdown.wait_for(|v| *v) => break, _ = t.tick() => {} } } }",
            "tokio's own interval": head.removeprefix(made) + " _ = t.tick() => {} r = rx.recv() => {} } } }",
            "no wait": head + " a = b.recv() => {} } } }",
            "in a comment": "// select! { _ = t.tick() => {} }\nfn g() { let s = \"select! { _ = t.tick() => {} }\"; }",
            "in a test": "#[cfg(test)]\nmod tests { async fn f() { select! { _ = t.tick() => {} _ = shutdown.changed() => {} } } }"}
    bad = {"not biased": head + " _ = shutdown.changed() => break, _ = t.tick() => {} } } }",
           "wait first": head + " biased; _ = t.tick() => {} _ = srx.changed() => break, } } }",
           "select_biased, wait first": head.replace("tokio::select!", "select_biased!") + " _ = t.tick() => {} _ = shutdown.changed() => break, } } }",
           "no stop": head + " biased; _ = t.tick() => {} r = rx.recv() => {} } } }",
           "a bound sleep": "async fn f() { let s = sim_seam::sleep_ms(\"x\", 5); tokio::pin!(s); loop { select! { _ = &mut s => {} r = rx.recv() => {} } } }",
           "awaited alone": made + "async fn f() { loop { t.tick().await; work(); } }",
           "after a test item": "#[cfg(test)]\nmod x;\n" + head + " _ = t.tick() => {} _ = shutdown.changed() => break } } }"}
    wrong = [n for n, t in good.items() if check([("a.rs", t)], {})[0]] + [n for n, t in bad.items() if len(check([("a.rs", t)], {})[0]) != 1]
    listed = {"a.rs::f": (1, "work")}
    if check([("a.rs", bad["no stop"])], listed)[0] or not check([("a.rs", good["stop first"])], listed)[0]: wrong.append("the baseline")
    twice = bad["no stop"][:-1] + bad["no stop"].removeprefix(made + "async fn f() {")
    if len(check([("a.rs", twice)], listed)[0]) != 1 or check([("a.rs", twice)], {"a.rs::f": (2, "work")})[0]: wrong.append("a second site in a listed function")
    print(f"check-stop-races: self-test {'failed: ' + ', '.join(wrong) if wrong else 'passed'} ({len(good) + len(bad) + 2} cases)")
    return bool(wrong)


def main():
    if "--self-test" in sys.argv: return self_test()
    names = subprocess.run(["git", "ls-files", "--", *(f"{c}/*.rs" for c in CRATES)], cwd=ROOT, capture_output=True, text=True, check=True).stdout.split()
    names = [n for n in names if not re.search(r"(_tests?|/tests|sim_seam)\.rs$|/tests/", n)]
    if len(names) < 50: print(f"check-stop-races: {len(names)} files found: not the repository?"); return True
    rows = [[c.strip() for c in l.split("|", 2)] for l in BASELINE.read_text().splitlines() if l.strip() and l[0] != "#"]
    baseline = {r[0]: (int(r[1]) if r[1:2] and r[1].isdigit() else 0, r[2] if r[2:] else "") for r in rows}
    bad, good = check([(n, (ROOT / n).read_text()) for n in names], baseline)
    bad += [f"{BASELINE.relative_to(ROOT)}: {k}: say what it races" for k, (_, v) in baseline.items() if not v]
    for b in bad: print(f"check-stop-races: {b}")
    print(f"check-stop-races: {good} recorded waits, {len(baseline)} sites that race no stop, {len(bad)} failures")
    return bool(bad)


sys.exit(main())
