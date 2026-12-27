#!/usr/bin/env python3
"""check-scene-names.py passes on the real scenes and fails on each planted stale name.

Two kinds of case, each requiring the check to exit 1 naming the fault:
  * a scene case copies the authored first-stem-fleet scene to a scratch directory and changes one name in it;
  * a code case copies the scene, the rule catalogue and every anchor into a scratch root, changes a name in
    the *code*, as a library rename would, and runs the check there with ``--root``. The example copies some
    library names (its recorder matches on them), so these cases show the check reads the library, not the copy.
Run from the repository root:  python3 scripts/test-check-scene-names.py
"""
import json
import shutil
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
    ("reason_of_another_rule", edit_event(lambda e: e.get("reason") == "completed", lambda e: e.update(reason="below_floor")),
     "reason below_floor is not one of prov.install's reasons"),
    ("reason_without_rule", edit_event(lambda e: e.get("reason") == "completed", lambda e: e.pop("rule")),
     "reason completed has no rule to belong to"),
    ("no_library_anchor", edit_header(lambda h: h.update(anchors=[a for a in h["anchors"] if "/examples/" in a])),
     "no anchor is a library file"),
    ("rule_in_alt", edit_header(lambda h: h["steps"][1].update(alt=h["steps"][1]["alt"].replace("prov.self_election", "prov.self_elect"))),
     "rule prov.self_elect is not in"),
    ("key_prefix", edit_event(lambda e: e.get("label", "").startswith("cap/"), lambda e: e.update(label="advert/{node_id}/demo/echo")),
     "the prefix advert/ is in no library anchor"),
    ("key_placeholder", edit_event(lambda e: e.get("label", "").startswith("installable/"), lambda e: e.update(label="installable/demo/echo/{artifact-id}")),
     "the placeholder {artifact-id} is in no library anchor"),
    ("capability", edit_header(lambda h: h["groups"][0]["decorations"][0].update(name="demo/reverb")),
     "capability demo/reverb is in no anchor"),
    ("anchor", edit_header(lambda h: h["anchors"].append("mycelium-wasm-host/examples/no_such_example.rs")),
     "anchor mycelium-wasm-host/examples/no_such_example.rs does not exist"),
]


# A library rename, planted in a copy of the code: (case, anchor file, old text, new text, expected message).
CODE_CASES = [
    ("code_reason_renamed", "mycelium-wasm-host/src/provisioner.rs", '"below_floor"', '"under_floor"',
     "reason below_floor is not a string literal in any library anchor"),
    ("code_placeholder_renamed", "mycelium-wasm-host/src/catalog.rs", "{artifact-hex}", "{artifact-id}",
     "the placeholder {artifact-hex} is in no library anchor"),
    ("code_prefix_renamed", ["src/capability.rs", "mycelium-wasm-host/src/provisioner.rs",
                             "mycelium-wasm-host/src/catalog.rs"], "cap/", "advert/",
     "the prefix cap/ is in no library anchor"),
]


# Verification policy rule 3: each case prints `@@case@@ <suite>::<case>` as it starts; --list names them all.
SUITE = "scripts/test-check-scene-names.py"


def case(name):
    print(f"@@case@@ {SUITE}::{name}", flush=True)


def code_case(lines, anchor, old, new):
    """Run the check over a scratch root holding the scene, the catalogue and the anchors, with one rename."""
    header = json.loads(lines[0])
    with tempfile.TemporaryDirectory(prefix="mycelium-scene-names-root-") as d:
        root = Path(d)
        for rel in header["anchors"] + ["docs/reference/rule-catalogue.json"]:
            (root / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(rel, root / rel)
        for one in [anchor] if isinstance(anchor, str) else anchor:
            target = root / one
            body = target.read_text(encoding="utf-8")
            assert old in body, f"{one} has no {old!r} to rename"
            target.write_text(body.replace(old, new), encoding="utf-8")
        scene = root / SCENE
        scene.parent.mkdir(parents=True, exist_ok=True)
        scene.write_text("\n".join(lines) + "\n", encoding="utf-8")
        return subprocess.run(CHECK + ["--root", str(root), str(scene)], capture_output=True, text=True)


def main():
    if sys.argv[1:] == ["--list"]:
        for name in ["baseline"] + [c[0] for c in CASES + CODE_CASES]:
            print(f"@@case-list@@ {SUITE}::{name}")
        return 0
    failures = 0
    case("baseline")
    base = subprocess.run(CHECK + [str(SCENE)], capture_output=True, text=True)
    if base.returncode != 0:
        print(f"FAIL baseline: the real scene fails the check:\n{base.stdout}{base.stderr}")
        failures += 1
    lines = [l for l in SCENE.read_text(encoding="utf-8").splitlines() if l.strip()]
    for name, mutate, expect in CASES:
        case(name)
        with tempfile.TemporaryDirectory(prefix="mycelium-scene-names-") as d:
            planted = Path(d) / SCENE.name
            planted.write_text("\n".join(mutate(list(lines))) + "\n", encoding="utf-8")
            r = subprocess.run(CHECK + [str(planted)], capture_output=True, text=True)
        if r.returncode != 1 or expect not in r.stdout:
            print(f"FAIL {name}: expected exit 1 naming {expect!r}; got {r.returncode}:\n{r.stdout}{r.stderr}")
            failures += 1
        else:
            print(f"ok   {name}")
    for name, anchor, old, new, expect in CODE_CASES:
        case(name)
        r = code_case(lines, anchor, old, new)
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
