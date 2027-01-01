#!/usr/bin/env python3
"""**Does this change need the compile and test jobs?** The `changes` job of `.github/workflows/ci.yml` asks, and the others wait for its answer.

`code=false` only for a pull request that changes nothing but pages nothing compiled or tested reads. Anything else is `code=true`: a push, the
weekly run, a diff that cannot be read, a file this script does not know. A page is

- a `*.md` file under `docs/` or in the root, or `mkdocs.yml`;
- added or changed, not deleted or renamed: code names pages (a rule's `docs` field, a refusal's text), and only a run of everything sees one gone;
- not under a directory whose files code reads by listing or building a name (`READ_DIRS`);
- not named as a path in code: a string in a source, a test, a manifest, a workflow or a shell script that is that page's path, or ends in it
  (`include_str!("../docs/…")`), or a directory above it (`root.join("docs")`). Found by reading the tree each time, so a new reader needs no entry here.

What still runs for a page: the `documentation` and `checks` jobs, which hold every check that compares pages with code. A feature page may name a
test. Those jobs refuse one that does not exist, and the `test-coverage` job of the last run on main has shown that every test there is runs.

Run: python3 scripts/ci-changes.py --base HEAD^1      prints `code=true|false` for $GITHUB_OUTPUT, and why on stderr
     python3 scripts/ci-changes.py --readers          the pages that code names, each with one place
     python3 scripts/ci-changes.py --self-test
"""
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
READ_DIRS = ("docs/reference/", "docs/examples/", "docs/assets/")
CODE = (".rs", ".py", ".ts", ".js", ".mjs", ".cjs", ".toml", ".json", ".yml", ".yaml", ".sh", ".html")
CODE_NAMES = ("Makefile", "Dockerfile")
# These name a page for a reader to open, and no test reads the page: each string is a descriptor's `docs` field. A page that is gone runs
# everything (above).
NAMES_ONLY = re.compile(r"(^|/)(rules|guarantee)\.rs$")
# The checks the `documentation` and `checks` jobs run: they read the pages, and run for a page too.
# The site's builder and its gates with them: they read every page, and the `documentation` job and `docs-site.yml` run them for a page.
CHECKS = re.compile(r"^scripts/(test-)?check-[a-z0-9-]+\.(py|sh|mjs)$|^scripts/(ci-changes|build-docs-site|sync-snippets|test-docs-site-gates)\.py$|^scripts/scene-to-mermaid\.mjs$")
# `#![doc = include_str!("…")]` is no comment: it compiles a page in.
COMMENT = re.compile(r"^\s*(//|#(?!!?\[)|\*|--|<!--)")
STRING = re.compile(r'"([^"\n]*)"|\'([^\'\n]*)\'')
DIRECTORY = re.compile(r"(?:\.{0,2}/)*(docs(?:/[\w-]+)*)/?")
PATH = re.compile(r"(?:\.{0,2}/)*((?:[\w.-]+/)*[\w.-]+\.(?:md|yml))")


def is_page(path: str) -> bool:
    if path.startswith(READ_DIRS):
        return False
    return path == "mkdocs.yml" or path.endswith(".md") and (path.startswith("docs/") or "/" not in path)


def tracked(root: Path) -> list[str]:
    return subprocess.run(["git", "-C", str(root), "ls-files"], capture_output=True, text=True, check=True).stdout.splitlines()


def readers(root: Path, files: list[str]) -> dict[str, str]:
    """{page: one place that names it as a path} over every file that is code."""
    pages = [f for f in files if is_page(f)]
    found: dict[str, str] = {}
    for f in files:
        name = f.rsplit("/", 1)[-1]
        if f.startswith("docs/") or f == "mkdocs.yml" or not (f.endswith(CODE) or name.startswith(CODE_NAMES)) or CHECKS.match(f) or NAMES_ONLY.search(f):
            continue
        try:
            text = (root / f).read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        shell = f.endswith((".sh", ".yml", ".yaml")) or name.startswith(CODE_NAMES)  # paths stand there without quotes
        for number, line in enumerate(text.splitlines(), 1):
            if ".md" not in line and "docs" not in line or COMMENT.match(line):
                continue
            strings = [a or b for a, b in STRING.findall(line)]
            named = [m.group(1) for s in strings if (m := PATH.fullmatch(s))]
            if shell:
                named += [m.group(1) for m in PATH.finditer(re.sub(r"\s#.*", "", line))]
            for above in (m.group(1) + "/" for s in strings if (m := DIRECTORY.fullmatch(s))):
                for page in pages:
                    if page.startswith(above):
                        found.setdefault(page, f"{f}:{number}")
            for path in named:
                for page in pages:
                    # A bare file name is the root's page; a longer one may leave out what stands before it.
                    if page == path or "/" in path and page.endswith("/" + path):
                        found.setdefault(page, f"{f}:{number}")
    return found


def verdict(changes: list[tuple[str, str]], read: dict[str, str]) -> tuple[bool, str]:
    """(code, why) for a diff's [(status, path)]."""
    if not changes:
        return True, "no changed file was read from the diff"
    for status, path in changes:
        if status not in ("A", "M"):
            return True, f"{path}: {status}, neither added nor changed in place"
        if not is_page(path):
            return True, f"{path} is not a page"
        if path in read:
            return True, f"{path} is read by {read[path]}"
    return False, f"{len(changes)} page(s), none read by code"


def diff(root: Path, base: str) -> list[tuple[str, str]]:
    out = subprocess.run(["git", "-C", str(root), "diff", "--no-renames", "--name-status", "-z", base, "HEAD"], capture_output=True, text=True, check=True).stdout
    parts = out.split("\0")[:-1]
    return list(zip(parts[::2], parts[1::2], strict=True))


def self_test() -> None:
    read = readers(ROOT, tracked(ROOT))
    # Pages the code is known to read, each in another way: compiled in from beside and from above, read at run time, built from a constant.
    for page, how in {"AGENTS.md": "src/agent_guide.rs", "docs/guide/24-commitments.md": "mycelium-commitment/",
                      "docs/guide/19-replay-and-simulation.md": "src/span_export.rs", "docs/guide/tutorials/07-the-first-hour.md": "tests/",
                      "README.md": ""}.items():
        assert read.get(page, "-").startswith(how), (page, read.get(page))
    with tempfile.TemporaryDirectory() as d:
        (Path(d) / "t.py").write_text("# 'docs/b/c.md'\nx = ROOT / 'docs' / 'a.md'\n")
        assert readers(Path(d), ["t.py", "docs/a.md", "docs/b/c.md", "R.md"]) == {"docs/a.md": "t.py:2", "docs/b/c.md": "t.py:2"}
        (Path(d) / "t.py").write_text("x = 'see docs/a.md'  # a mention\ny = '../docs/b/c.md'\n")
        assert readers(Path(d), ["t.py", "docs/a.md", "docs/b/c.md"]) == {"docs/b/c.md": "t.py:2"}
        (Path(d) / "l.rs").write_text('#![doc = include_str!("../docs/a.md")]\n')
        assert readers(Path(d), ["l.rs", "docs/a.md"]) == {"docs/a.md": "l.rs:1"}
    assert len(read) < 40, f"{len(read)} pages count as read by code: a tool that reads them all belongs in CHECKS"
    code = lambda *changes: verdict(list(changes), read)[0]
    for page in ("docs/operations/deployment.md", "docs/features/skills.md", "docs/wiki/wiki.md", "CHANGELOG.md", "docs/guide/new.md"):
        assert not code(("M", page)) and not code(("A", page)), (page, verdict([("M", page)], read))
        assert code(("D", page)) and code(("R100", page)), page
        assert code(("M", page), ("M", "src/lib.rs")) and code(("M", "src/lib.rs"), ("M", page))
    for other in ("src/lib.rs", "Cargo.lock", ".github/workflows/ci.yml", "scripts/check-positioning.sh", "docs/reference/unit-file.md", "docs/reference/new.md",
                  "docs/features/registry.toml", "docs/assets/x.svg", "examples/README.md", "mycelium-py/README.md", "docs/x.html", "Makefile", "docs/a.py"):
        assert code(("M", other)), other
    assert verdict([], read)[0], "an empty diff is a diff that was not read"
    for event in ("push", "schedule", "workflow_dispatch", ""):
        assert answer(event, "HEAD")[0], event
    assert answer("pull_request", "no-such-ref")[0]
    print(f"ci-changes: self-test ok ({len(read)} pages named in code)")


def answer(event: str, base: str) -> tuple[bool, str]:
    if event != "pull_request":
        return True, f"the event is {event or 'not named'}: everything runs"
    try:
        return verdict(diff(ROOT, base), readers(ROOT, tracked(ROOT)))
    except (subprocess.CalledProcessError, ValueError) as e:
        return True, f"the diff could not be read: {e}"


def main() -> None:
    args = sys.argv[1:]
    if args == ["--self-test"]:
        self_test()
    elif args == ["--readers"]:
        for page, place in sorted(readers(ROOT, tracked(ROOT)).items()):
            print(f"{page}  {place}")
    elif len(args) == 2 and args[0] == "--base":
        code, why = answer(os.environ.get("GITHUB_EVENT_NAME", ""), args[1])
        print(f"ci-changes: {'everything runs' if code else 'pages only'}: {why}", file=sys.stderr)
        print(f"code={'true' if code else 'false'}")
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
