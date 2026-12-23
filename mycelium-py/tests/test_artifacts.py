"""
The artifact publish verb (plan A3). A stub answers with the JSON `/gateway/artifacts/publish`
emits, so no node is needed. What matters is that the line goes out untouched and a refusal keeps
the gateway's own name for itself — `untrusted publisher` is not the same event as `unsigned entry`.
"""

from __future__ import annotations

import json
import re
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest

from mycelium import ArtifactError, MyceliumAgent


class _Stub(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    status: int = 200
    reply: dict = {}
    seen: list = []

    def do_POST(self) -> None:  # noqa: N802
        raw = self.rfile.read(int(self.headers.get("Content-Length", 0)) or 0)
        _Stub.seen.append(("POST", self.path, json.loads(raw or b"{}"), self.headers.get("Authorization")))
        data = json.dumps(_Stub.reply).encode()
        self.send_response(_Stub.status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_: object) -> None:
        pass


@pytest.fixture
def port():
    _Stub.seen = []
    server = ThreadingHTTPServer(("127.0.0.1", 0), _Stub)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield server.server_address[1]
    finally:
        server.shutdown()


LINE = "01000102" * 20


def test_publish_posts_the_line_as_is_with_the_bearer_and_returns_the_receipt(port):
    _Stub.status = 200
    _Stub.reply = {"key": "installable/route/optimize/ab", "artifact": "ab", "signer": "ed25519:cd",
                   "kind": "wasm-component", "provides": {"ns": "route", "name": "optimize"}}
    receipt = MyceliumAgent("127.0.0.1", port, token="artpub").artifacts().publish("  " + LINE + "\n")
    assert receipt["key"] == "installable/route/optimize/ab"
    method, path, body, auth = _Stub.seen[-1]
    assert (method, path) == ("POST", "/gateway/artifacts/publish")
    assert body == {"entry_hex": LINE}, "the signed line travels untouched (trimmed only)"
    assert auth == "Bearer artpub"


def test_a_refusal_keeps_the_gateway_s_name_for_it(port):
    _Stub.status = 403
    _Stub.reply = {"error": "untrusted publisher", "detail": "ed25519:cd is not in this node's trusted publishers"}
    with pytest.raises(ArtifactError) as e:
        MyceliumAgent("127.0.0.1", port).artifacts().publish(LINE)
    assert e.value.kind == "untrusted publisher"
    assert e.value.status == 403
    assert "trusted publishers" in e.value.detail

    _Stub.status, _Stub.reply = 403, {"error": "insufficient scope", "required_scope": "artifact:publish"}
    with pytest.raises(ArtifactError) as e:
        MyceliumAgent("127.0.0.1", port).artifacts().publish(LINE)
    assert e.value.kind == "insufficient scope"
    assert e.value.detail == "artifact:publish"

    # ER12: the other 409, told apart by kind; the 503 for a line refused before anything was applied;
    # (ER43) the 507 for a store at its live-entry cap; and (#1080) SR9's and SR5's 403s, snake_case as sent.
    for status, kind, detail in [
        (403, "reserved_namespace", "artifact/x is a substrate namespace or a plumbing mark, which no publisher may "
                                    "provide (deprecations.md §235)"),
        (403, "namespace_not_bound", "ed25519:cd has no binding on this node ([hosts].publisher_namespaces), so it may "
                                     "provide no namespace here, not route/x (deprecations.md §243)"),
        (409, "superseded", "a newer value already holds this key, and last-writer-wins kept it; read it before publishing again"),
        (503, "not written", "the KV write was refused before anything was applied: write rejected: key + value exceeds "
                             "MAX_KV_WRITE_BYTES (10420224 bytes)"),
        (507, "store_full", "store_full: this node's store is at its live-entry cap (max_store_entries = 4) and refused "
                            "installable/route/optimize/ab; nothing was applied, and the record was neither appended "
                            "to the WAL nor gossiped"),
    ]:
        _Stub.status, _Stub.reply = status, {"error": kind, "detail": detail}
        with pytest.raises(ArtifactError) as e:
            MyceliumAgent("127.0.0.1", port).artifacts().publish(LINE)
        assert (e.value.kind, e.value.status, e.value.detail) == (kind, status, detail)


@pytest.mark.asyncio
async def test_the_async_verb_is_the_same_call(port):
    _Stub.status, _Stub.reply = 409, {"error": "librarian-managed signer", "detail": "publish to the library instead"}
    with pytest.raises(ArtifactError) as e:
        await MyceliumAgent("127.0.0.1", port).artifacts().apublish(LINE)
    assert e.value.kind == "librarian-managed signer"


# #1080: the drift check. Every refusal `gw_publish` names must be in both SDKs' module docs, read
# from the route's source, so a new refusal at the route fails here until the SDKs document it.
# Skipped where the repo is not beside the package (an sdist).
_REPO = Path(__file__).resolve().parents[2]
_ROUTE = _REPO / "mycelium-wasm-host" / "src" / "gateway.rs"
_TS = _REPO / "mycelium-ts" / "src" / "artifacts.ts"


def _route_refusal_kinds() -> set[str]:
    src = _ROUTE.read_text(encoding="utf-8")
    start = src.index("async fn gw_publish(")
    body = src[start : src.index("\n}\n", start)]
    return set(re.findall(r'refuse\(\s*StatusCode::\w+,\s*"([^"]+)"', body))


@pytest.mark.skipif(not (_ROUTE.is_file() and _TS.is_file()), reason="the route's source and the TS SDK are not beside this package")
def test_both_sdk_docs_name_every_refusal_the_publish_route_answers():
    import mycelium.artifacts as artifacts

    kinds = _route_refusal_kinds()
    assert {"untrusted publisher", "malformed entry", "store_full"} <= kinds, f"the extraction found too little: {kinds}"
    ts = _TS.read_text(encoding="utf-8")
    # A kind may wrap across doc lines: read each doc as one line (the TS one without its ` * ` gutters).
    ts_doc = " ".join(" ".join(re.sub(r"^\s*/?\*+/?", "", line) for line in ts[: ts.index("*/")].splitlines()).split())
    py_doc = " ".join((artifacts.__doc__ or "").split())
    missing_py = sorted(k for k in kinds if f"``{k}``" not in py_doc)
    missing_ts = sorted(k for k in kinds if f"`{k}`" not in ts_doc)
    assert not missing_py and not missing_ts, f"undocumented refusals: mycelium-py {missing_py}, mycelium-ts {missing_ts}"
