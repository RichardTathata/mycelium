#!/usr/bin/env python3
"""check-scene-names.py passes on the real scenes and fails on each planted stale name.

Each case copies the authored first-stem-fleet scene to a scratch directory, changes one name, and requires the
check to exit 1 naming it. Run from the repository root:  python3 scripts/test-check-scene-names.py
"""
import json
import subprocess
import sys
import tempfile
from pathlib import Path

SCENE = Path("docs/examples/scenes/first-stem-fleet.scene.jsonl")
CHECK = [sys.executable, "scripts/check-scene-names.py"]


def edit_header(f):
    def run(lines):
        h = json.loads(lines[0])
        f(h)
        return [json.dumps(h)] + lines[1:]
    return run


def edit_event(match, f):
    def run(lines):
        out, done = [lines[0]], False
        for l in lines[1:]:
            e = json.loads(l)
            if not done and match(e):
                f(e)
                done = True
            out.append(json.dumps(e))
        assert done, "the case's event is in the scene"
        return out
    return run


CASES = [
    ("rule", edit_event(lambda e: e.get("rule") == "prov.self_election", lambda e: e.update(rule="prov.self_selection")),
     "rule prov.self_selection is not in"),
    ("reason", edit_event(lambda e: e.get("reason") == "below_floor", lambda e: e.update(reason="under_floor")),
     "reason under_floor is not a string literal"),
    ("rule_in_alt", edit_header(lambda h: h["steps"][1].update(alt=h["steps"][1]["alt"].replace("prov.self_election", "prov.self_elect"))),
     "rule prov.self_elect is not in"),
    ("key_prefix", edit_event(lambda e: e.get("label", "").startswith("cap/"), lambda e: e.update(label="advert/{node_id}/demo/echo")),
     "the prefix advert/ is in no anchor"),
    ("key_placeholder", edit_event(lambda e: e.get("label", "").startswith("installable/"), lambda e: e.update(label="installable/demo/echo/{artifact-id}")),
     "the placeholder {artifact-id} is in no anchor"),
    ("capability", edit_header(lambda h: h["groups"][0]["decorations"][0].update(name="demo/reverb")),
     "capability demo/reverb is in no anchor"),
    ("anchor", edit_header(lambda h: h["anchors"].append("mycelium-wasm-host/examples/no_such_example.rs")),
     "anchor mycelium-wasm-host/examples/no_such_example.rs does not exist"),
]


def main():
    failures = 0
    base = subprocess.run(CHECK + [str(SCENE)], capture_output=True, text=True)
    if base.returncode != 0:
        print(f"FAIL baseline: the real scene fails the check:\n{base.stdout}{base.stderr}")
        failures += 1
    lines = [l for l in SCENE.read_text(encoding="utf-8").splitlines() if l.strip()]
    for name, mutate, expect in CASES:
        with tempfile.TemporaryDirectory(prefix="mycelium-scene-names-") as d:
            planted = Path(d) / SCENE.name
            planted.write_text("\n".join(mutate(list(lines))) + "\n", encoding="utf-8")
            r = subprocess.run(CHECK + [str(planted)], capture_output=True, text=True)
        if r.returncode != 1 or expect not in r.stdout:
            print(f"FAIL {name}: expected exit 1 naming {expect!r}; got {r.returncode}:\n{r.stdout}{r.stderr}")
            failures += 1
        else:
            print(f"ok   {name}")
    if failures:
        print(f"{failures} failed")
        return 1
    print("check-scene-names: every planted stale name is caught")
    return 0


if __name__ == "__main__":
    sys.exit(main())
