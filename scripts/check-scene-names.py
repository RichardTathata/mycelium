#!/usr/bin/env python3
"""Every real name an authored scene shows exists in the code (docs refresh, D20: a scene is checked by name).

An authored scene (``docs/examples/scenes/*.jsonl``, the version-2 flow-trace format in
``docs/examples/traces/FORMAT.md``) is drawn with the example's real identifiers. It goes stale when one of them
leaves the code, not when the tree changes, so this check greps for each one:

  * every **rule id** — an event's ``rule``, and any ``<ns>.<name>`` token in a step's text or a label whose
    namespace is a rule namespace — is an id in ``docs/reference/rule-catalogue.json``;
  * every **reason** (an event's ``reason``) comes with the event's ``rule``, is one of that rule's reasons in the
    catalogue, and appears as a quoted string literal in a **library** anchor. A refusal the catalogue has no rule
    for is named by its type instead, in CamelCase (``AlreadyAwarded``): then it is a word in a library anchor;
  * every reason written after a rule in a step's text, as ``(prov.install: completed)``, is one of that rule's;
  * every **key path** (a label or a step's text that starts with ``<prefix>/`` and has a ``{placeholder}`` or
    more than one segment): its first segment and ``/``, and each ``{placeholder}``, appear in a library anchor;
    each other literal segment (the example's own names, such as ``demo``) appears in any anchor;
  * every **capability** a chip or a floor names (``ns/name``) appears in an anchor: it is the example's own name;
  * every **anchor** path exists, and at least one is a library file.

A **library** anchor is one outside an ``examples/`` directory. The example itself is an anchor only for its own
names: a recorder that copies a library name into the example (as ``first_stem_fleet --record`` does) must not
let the scene pass after that name leaves the library.

Usage: check-scene-names.py [scene.jsonl ...]   (default: every scene under docs/examples/scenes/)
       check-scene-names.py --root DIR [...]    (resolve paths against DIR; the test uses it)
Exits 1 naming each name it could not find, and the scene and line it came from. No third-party packages.
"""
import json
import re
import sys
from pathlib import Path

VARIANT = re.compile(r"[A-Z][A-Za-z0-9]+")
RULE_REASON = re.compile(r"\b([a-z][a-z0-9]*\.[a-z][a-z0-9_]*): ([a-z][a-z0-9_]*)\b")
RULE_TOKEN = re.compile(r"\b([a-z][a-z0-9]*)\.([a-z][a-z0-9_]*)\b")
KEY_TOKEN = re.compile(r"\b([a-z][a-z0-9_]*)/((?:[A-Za-z0-9_.{}-]+/)*[A-Za-z0-9_.{}-]+)")
PLACEHOLDER = re.compile(r"\{[^{}]+\}")


def load(path):
    lines = [l for l in path.read_text(encoding="utf-8").splitlines() if l.strip()]
    if not lines:
        raise ValueError("it is empty")
    header = json.loads(lines[0])
    if header.get("format") != "mycelium-flow-trace" or header.get("version") != 2:
        raise ValueError("line 1 is not a version-2 mycelium-flow-trace header")
    return header, [(i + 2, json.loads(l)) for i, l in enumerate(lines[1:])]


def check(scene, root):
    problems = []
    try:
        header, events = load(scene)
    except (ValueError, json.JSONDecodeError) as e:
        return [f"{scene}: {e}"]
    catalogue = json.loads((root / "docs/reference/rule-catalogue.json").read_text(encoding="utf-8"))
    rule_ids = {r["id"] for r in catalogue["rules"]}
    rule_ns = {i.split(".", 1)[0] for i in rule_ids}
    reasons_of = {r["id"]: {x for o in r.get("outcomes", []) for x in o.get("reasons", [])} for r in catalogue["rules"]}
    anchors = header.get("anchors") or []
    if not anchors:
        problems.append(f"{scene}: line 1: the header names no anchors to check names against")
    text = library = ""
    for a in anchors:
        p = root / a
        if not p.is_file():
            problems.append(f"{scene}: line 1: anchor {a} does not exist")
            continue
        body = p.read_text(encoding="utf-8") + "\n"
        text += body
        if "examples" not in Path(a).parts:
            library += body
    if anchors and not any("examples" not in Path(a).parts for a in anchors):
        problems.append(f"{scene}: line 1: no anchor is a library file, so no library name can be checked")

    def where(line):
        return f"{scene}: line {line}"

    def rule(line, rid):
        if rid not in rule_ids:
            problems.append(f"{where(line)}: rule {rid} is not in docs/reference/rule-catalogue.json")

    def prose(line, s):
        for ns, name in RULE_TOKEN.findall(s):
            if ns in rule_ns:
                rule(line, f"{ns}.{name}")
        for rid, reason in RULE_REASON.findall(s):
            if rid in reasons_of and reason not in reasons_of[rid]:
                problems.append(f"{where(line)}: reason {reason} is not one of {rid}'s reasons in the catalogue")
        for m in KEY_TOKEN.finditer(s):
            first, rest = m.group(1), m.group(2)
            segments = rest.split("/")
            if len(segments) < 2 and not PLACEHOLDER.search(rest):
                continue  # a capability (ns/name), checked as one when a chip or floor names it
            if not re.search(rf"(?<![A-Za-z0-9_]){re.escape(first)}/", library):
                problems.append(f"{where(line)}: key path {m.group(0)}: the prefix {first}/ is in no library anchor")
            for seg in segments:
                for ph in PLACEHOLDER.findall(seg):
                    if ph not in library:
                        problems.append(f"{where(line)}: key path {m.group(0)}: the placeholder {ph} is in no library anchor")
                lit = PLACEHOLDER.sub("", seg)
                if lit and not re.search(rf"\b{re.escape(lit)}\b", text):
                    problems.append(f"{where(line)}: key path {m.group(0)}: the segment {lit} is in no anchor")

    def capability(line, name):
        if name and name not in text:
            problems.append(f"{where(line)}: capability {name} is in no anchor")

    for s in header.get("steps", []):
        prose(1, s.get("alt", ""))
        prose(1, s.get("label", ""))
    for c in header.get("components", []) + header.get("groups", []):
        for d in c.get("decorations", []):
            if d.get("deco") in ("chip", "floor"):
                capability(1, d.get("name"))
    for line, e in events:
        if isinstance(e.get("rule"), str):
            rule(line, e["rule"])
        if isinstance((e.get("set") or {}).get("rule"), str):
            rule(line, e["set"]["rule"])
        if isinstance(e.get("reason"), str):
            reason, rid = e["reason"], e.get("rule") or (e.get("set") or {}).get("rule")
            if not isinstance(rid, str) and VARIANT.fullmatch(reason):
                if not re.search(rf"\b{reason}\b", library):
                    problems.append(f"{where(line)}: reason {reason} is a word in no library anchor")
                continue
            if not isinstance(rid, str):
                problems.append(f"{where(line)}: reason {reason} has no rule to belong to")
            elif rid in reasons_of and reason not in reasons_of[rid]:
                problems.append(f"{where(line)}: reason {reason} is not one of {rid}'s reasons in the catalogue")
            if f'"{reason}"' not in library:
                problems.append(f"{where(line)}: reason {reason} is not a string literal in any library anchor")
        for k in ("label", "text"):
            if isinstance(e.get(k), str):
                prose(line, e[k])
        if e.get("deco") in ("chip", "floor") and isinstance((e.get("set") or {}).get("name"), str):
            capability(line, e["set"]["name"])
    return problems


def main(argv):
    root = Path(".")
    if argv[:1] == ["--root"]:
        root, argv = Path(argv[1]), argv[2:]
    scenes = [Path(a) for a in argv] or sorted((root / "docs/examples/scenes").glob("*.jsonl"))
    if not scenes:
        print("check-scene-names: no scene to check")
        return 1
    problems = []
    for s in scenes:
        problems += check(s, root)
    for p in problems:
        print(p)
    if problems:
        print(f"check-scene-names: {len(problems)} name(s) not found in the code")
        return 1
    print(f"check-scene-names: every name in {len(scenes)} scene(s) is in the code")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
