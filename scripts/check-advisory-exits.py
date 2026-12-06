#!/usr/bin/env python3
"""Has the way out of an accepted advisory opened? (rust-ecosystem-watch, the watched advisories.)

CI's `cargo audit` step (`.github/workflows/ci.yml`, job `audit`) accepts a few advisories by id, each with a date and a
reason, because no fixed version existed when it was accepted. An accepted advisory is a debt with an exit: a patched
release, or the crate that pulls it in dropping it. This script checks each exit mechanically, so the upgrade is made
the week the exit opens, not when someone next reads the watch doc.

For every advisory in WATCH it reports:
  1. the advisory itself: does RustSec now list a patched version (or has it been withdrawn)?
  2. the crate it comes through (`via`, the crate that depends on it **directly**): does the newest stable release of
     `via` on crates.io still depend on the advisory's crate? If not, upgrading `via` removes it. A transitive path
     (wgpu → wgpu-hal → metal → paste) needs its row's `via` set to the direct dependent, and the row's exit text to
     say what upgrade reaches it.
  3. informational: the lockfile's versions of both crates, and the newest published ones.

It also cross-checks WATCH against the ignore lists in ci.yml: an ignored id with no WATCH row, or a WATCH row whose id
is no longer ignored, is an error (a watch nobody runs, or a stale one).

Exit status: 0 no exit open; 1 an exit is open (or WATCH and ci.yml disagree); 2 could not check (network, parse).
Runs in CI on main pushes and the weekly schedule (job `advisory-exits`), never on a pull request: the answer depends on
crates.io and RustSec, not on the change under review.

Usage:
  scripts/check-advisory-exits.py            # check every watched advisory
  scripts/check-advisory-exits.py --list     # print WATCH and the ci.yml ignores, no network
"""

import http.client
import json
import re
import sys
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CI = ROOT / ".github" / "workflows" / "ci.yml"
UA = "mycelium-ci-advisory-exits (+https://github.com/RichardTathata/mycelium)"

# One row per accepted advisory. `lockfile` is the lockfile ci.yml accepts it in; `via` the crate it reaches the tree
# through; `exit` the condition, in words, that the checks below test; `upstream` what to follow; `issue` ours.
WATCH = [
    {
        "id": "RUSTSEC-2026-0543",
        "crate": "chrono",
        "via": "object_store",
        "lockfile": "Cargo.lock",
        "exit": "an object_store release that no longer depends on chrono (needs its next breaking release), or a "
                "patched chrono",
        "upstream": "https://github.com/apache/arrow-rs-object-store/issues/909",
        "issue": "https://github.com/RichardTathata/mycelium/issues/908",
    },
    {
        "id": "RUSTSEC-2026-0542",
        "crate": "humantime",
        "via": "object_store",
        "lockfile": "Cargo.lock",
        "exit": "an object_store release that no longer depends on humantime (apache/arrow-rs-object-store#938, merged "
                "2026-12-05, vendors it; not yet released), or a patched humantime",
        "upstream": "https://github.com/apache/arrow-rs-object-store/pull/938",
        "issue": "https://github.com/RichardTathata/mycelium/issues/909",
    },
]


def fetch(url):
    req = urllib.request.Request(url, headers={"User-Agent": UA})
    with urllib.request.urlopen(req, timeout=30) as r:
        return r.read().decode("utf-8")


def ci_ignores(text):
    """{lockfile: {advisory ids}} from the audit step's `case` arms in ci.yml."""
    out = {}
    for m in re.finditer(r"^\s*([\w./-]*Cargo\.lock)\)\s*ignore=\(([^)]*)\)", text, re.M):
        out[m.group(1)] = set(re.findall(r"--ignore\s+(RUSTSEC-\d{4}-\d{4})", m.group(2)))
    return out


def lock_versions(text, name):
    """Every version of `name` in a Cargo.lock."""
    return re.findall(r'\[\[package\]\]\nname = "' + re.escape(name) + r'"\nversion = "([^"]+)"', text)


def advisory_patched(md):
    """(patched list, withdrawn?) from a RustSec advisory's TOML front matter."""
    m = re.search(r"^patched\s*=\s*\[(.*?)\]", md, re.M | re.S)
    patched = re.findall(r'"([^"]+)"', m.group(1)) if m else []
    withdrawn = re.search(r"^withdrawn\s*=", md, re.M) is not None
    return patched, withdrawn


def newest_stable(crate):
    return json.loads(fetch(f"https://crates.io/api/v1/crates/{crate}"))["crate"]["max_stable_version"]


def depends_on(crate, version, dep):
    """Does `crate` `version` declare `dep` as a normal (non-dev) dependency? Returns the requirement or None."""
    deps = json.loads(fetch(f"https://crates.io/api/v1/crates/{crate}/{version}/dependencies"))["dependencies"]
    for d in deps:
        if d["crate_id"] == dep and d["kind"] != "dev":
            return d["req"] + (" (optional)" if d["optional"] else "")
    return None


def main(argv):
    ignores = ci_ignores(CI.read_text())
    if not ignores:
        print("check-advisory-exits: found no ignore list in ci.yml (has the audit step moved?)", file=sys.stderr)
        return 2
    if "--list" in argv:
        for lock, ids in sorted(ignores.items()):
            print(f"ci.yml ignores in {lock}: {', '.join(sorted(ids)) or '(none)'}")
        for w in WATCH:
            print(f"WATCH {w['id']} {w['crate']} via {w['via']} ({w['lockfile']}): {w['exit']}")
        return 0

    status = 0
    watched = {(w["lockfile"], w["id"]) for w in WATCH}
    ignored = {(lock, i) for lock, ids in ignores.items() for i in ids}
    for lock, i in sorted(ignored - watched):
        print(f"::error::{i} is ignored in {lock} (ci.yml) but has no WATCH row in scripts/check-advisory-exits.py")
        status = 1
    for lock, i in sorted(watched - ignored):
        print(f"::error::{i} has a WATCH row but ci.yml no longer ignores it in {lock}: remove the row")
        status = 1

    for w in WATCH:
        try:
            lock = (ROOT / w["lockfile"]).read_text()
            locked_crate = ", ".join(lock_versions(lock, w["crate"])) or "absent"
            locked_via = ", ".join(lock_versions(lock, w["via"])) or "absent"
            patched, withdrawn = advisory_patched(fetch(
                f"https://raw.githubusercontent.com/rustsec/advisory-db/main/crates/{w['crate']}/{w['id']}.md"))
            via_new = newest_stable(w["via"])
            req = depends_on(w["via"], via_new, w["crate"])
            crate_new = newest_stable(w["crate"])
        # Any network or parse failure is "could not check" (exit 2), never "an exit opened" (exit 1): a truncated
        # body (`http.client.IncompleteRead`) or a dropped connection is an `http.client.HTTPException` (#915's review).
        except (urllib.error.URLError, http.client.HTTPException, OSError, KeyError, ValueError) as e:
            print(f"::error::{w['id']}: could not check ({e})")
            status = max(status, 2)
            continue

        print(f"{w['id']} ({w['crate']} via {w['via']}, {w['lockfile']})")
        print(f"  locked: {w['crate']} {locked_crate}; {w['via']} {locked_via}")
        print(f"  newest: {w['crate']} {crate_new}; {w['via']} {via_new} -> {w['crate']} {req or 'not a dependency'}")
        print(f"  exit:   {w['exit']}")
        print(f"  follow: {w['upstream']}  (ours: {w['issue']})")
        opened = []
        if patched:
            opened.append(f"RustSec lists a patched {w['crate']}: {', '.join(patched)}")
        if withdrawn:
            opened.append("the advisory is withdrawn")
        if locked_crate == "absent":
            opened.append(f"{w['crate']} is no longer in {w['lockfile']}: the exit is taken, the ignore is dead")
        elif not req:
            opened.append(f"{w['via']} {via_new} no longer depends on {w['crate']}")
        if opened:
            for o in opened:
                print(f"::warning title=Advisory exit open: {w['id']}::{o}. Upgrade this week and drop the ignore "
                      f"(ci.yml), the WATCH row and the watch-doc entry; close {w['issue']}.")
            status = max(status, 1)
        else:
            print("  state:  still blocked")
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
