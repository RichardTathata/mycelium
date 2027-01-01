"""The Python and the TypeScript package give the same names: what one knows of a node, the other does too.

A difference is written down here with its reason. Read from the sources: no node, and no TypeScript tools.
"""

import ast
import re
from pathlib import Path

import pytest

import mycelium

TS = Path(__file__).parents[2] / "mycelium-ts" / "src"

#: Names of one package only, and why.
ONLY_PYTHON = {
    "DeliveryUnknown": "TypeScript: DeliveryUnknownError",
    "ReasonClient": "TypeScript has no client of the reasoning companion",
    "ReasonError": "the same",
    "NoProviderError": "the same",
    "RouteExhaustedError": "the same",
    "TypedCallError": "typed calls stand on pydantic",
    "call_typed": "the same",
    "canonical_json": "TypeScript: inside the signer",
    "client_arguments_digest": "the same",
}
ONLY_TYPESCRIPT = {
    "DeliveryUnknownError": "Python: DeliveryUnknown",
    "SseOverflowError": "the SSE reader is TypeScript's own",
    "sseStream": "the same",
    "DEFAULT_TIMEOUT_MS": "Python: a handle's timeout argument",
    "TOKEN_ENV": "Python: mycelium._pool",
    "authHeaders": "the same",
    "baseUrl": "the same",
    "resolveToken": "the same",
    "mandateArgumentsDigest": "Python: arguments_digest takes both",
    "provideRefusal": "Python: inside the agent",
    "scheduleToml": "Python: ScheduleDeclaration.to_toml",
}
#: TypeScript has one form of each verb, and nothing to close.
ONLY_VERBS = {
    "MyceliumAgent": {"aclose", "close", "arespond_tool", "declare_from", "runSchedule"},
    "A2aClient": {"close"},
    "McpClient": {"close"},
    "Federation": {"acall", "aconnect"},
    "Artifacts": {"apublish"},
}


def _same(name: str) -> str:
    return name.replace("_", "").lower()


def _typescript_values() -> set[str]:
    """What `index.ts` exports that exists when it runs: no interface and no type. `eve.ts` is TypeScript's own."""
    sources = {p.name: p.read_text() for p in TS.glob("*.ts") if p.name != "eve.ts"}
    values = {m[1] for s in sources.values() for m in re.finditer(r"^export (?:async )?(?:class|function\*?|const) (\w+)", s, re.M)}
    exported = {n.strip() for m in re.finditer(r"export \{([^}]*)\}", sources["index.ts"]) for n in m[1].split(",")}
    return values & exported


def _verbs(python: str, typescript: str, cls: str) -> tuple[set[str], set[str]]:
    tree = ast.parse((Path(mycelium.__file__).parent / f"{python}.py").read_text())
    body = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == cls).body
    ours = {f.name for f in body if isinstance(f, (ast.FunctionDef, ast.AsyncFunctionDef)) and not f.name.startswith("_")}
    text = (TS / f"{typescript}.ts").read_text()
    text = text[text.index(f"class {cls} "):]
    text = text[: text.index("\n}\n")]
    theirs = {m[1] for m in re.finditer(r"^  (?:async )?\*?(?:get )?(\w+)(?:<[^>]*>)?\(", text, re.M)} - {"constructor"}
    return ours, theirs


def _apart(ours: set[str], theirs: set[str]) -> tuple[set[str], set[str]]:
    a, b = {_same(n): n for n in ours}, {_same(n): n for n in theirs}
    return {a[k] for k in a.keys() - b.keys()}, {b[k] for k in b.keys() - a.keys()}


def test_both_packages_export_the_same_names():
    python = {n for n in mycelium.__all__ if callable(getattr(mycelium, n)) or n.isupper()}
    types = set(re.findall(r"^export interface (\w+)", "\n".join(p.read_text() for p in TS.glob("*.ts")), re.M))
    only_python, only_typescript = _apart(python - types, _typescript_values())
    assert only_python == ONLY_PYTHON.keys()
    assert only_typescript == ONLY_TYPESCRIPT.keys()


@pytest.mark.parametrize(
    "module, cls",
    [("agent", "MyceliumAgent"), ("a2a", "A2aClient"), ("a2a", "A2aError"), ("a2a", "ActionRefusedError"), ("mcp", "McpClient"),
     ("federation", "Federation"), ("federation", "FederationError"), ("tuple", "TupleSpace"), ("blackboard", "Blackboard"),
     ("wiki", "Wiki"), ("artifacts", "Artifacts")],
)
def test_both_clients_have_the_same_verbs(module, cls):
    ours, theirs = _verbs(module, module, cls)
    only_python, only_typescript = _apart(ours, theirs)
    assert ours and only_python | only_typescript == ONLY_VERBS.get(cls, set())
