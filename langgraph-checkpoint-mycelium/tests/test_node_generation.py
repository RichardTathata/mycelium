"""A node of another generation is refused before the first call, on both clients; silence is no mismatch."""

import asyncio
import json
import re
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest

from langgraph_checkpoint_mycelium import IncompatibleNodeError, MyceliumCheckpointSaver, _node

CONFIG = {"configurable": {"thread_id": "t", "checkpoint_ns": ""}}


class _Node(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    health: dict = {}
    report: tuple = (403, {})
    seen: list = []
    agents: set = set()

    def do_GET(self) -> None:  # noqa: N802
        path = self.path.split("?")[0]
        _Node.seen.append(path)
        _Node.agents.add(self.headers.get("User-Agent"))
        status, body = {"/health": (200, _Node.health), "/gateway/guarantees": _Node.report}.get(path, (200, {"keys": [], "found": False}))
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_: object) -> None:
        pass


@pytest.fixture
def port(monkeypatch):
    monkeypatch.delenv("MYCELIUM_GATEWAY_TOKEN", raising=False)
    _Node.health, _Node.report, _Node.seen, _Node.agents = {"node_id": "n:1", "api": 3}, (403, {}), [], set()
    server = ThreadingHTTPServer(("127.0.0.1", 0), _Node)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    yield server.server_address[1]
    server.shutdown()
    server.server_close()


def _reads(port: int) -> list:
    return [lambda: MyceliumCheckpointSaver("127.0.0.1", port).get_tuple(CONFIG),
            lambda: asyncio.run(MyceliumCheckpointSaver("127.0.0.1", port).aget_tuple(CONFIG))]


def test_one_look_for_an_address(port):
    for read in _reads(port) * 2:
        assert read() is None
    assert _Node.seen.count("/health") == 1, _Node.seen
    assert _Node.agents == {f"langgraph-checkpoint-mycelium/{_node.VERSION}"}


@pytest.mark.parametrize("health, report, named", [
    ({"node_id": "n:1"}, (200, {"version": "2.46.0"}), "2.46.0"),
    ({"node_id": "n:1"}, (403, {}), None),
    ({"node_id": "n:1", "api": 4}, (200, {"version": "4.0.0"}), "API 4"),
])
def test_another_generation_is_refused_and_never_read_as_no_checkpoint(port, health, report, named):
    _Node.health, _Node.report = health, report
    for read in _reads(port):
        with pytest.raises(IncompatibleNodeError) as e:
            read()
        assert e.value.node_version == named
    assert set(_Node.seen) <= {"/health", "/gateway/guarantees"}, "nothing else was sent"


def test_silence_is_no_mismatch(port):
    _Node.health = {"status": "a proxy's own page"}
    assert _reads(port)[0]() is None


def test_a_node_replaced_behind_the_address_is_asked_after_a_failed_connection(port, monkeypatch):
    monkeypatch.setattr(_node, "AGAIN_SECS", 0.0)
    assert _reads(port)[0]() is None
    _node.LOOKS.lost(f"http://127.0.0.1:{port}")
    _Node.health = {"node_id": "n:1", "api": 4}
    with pytest.raises(IncompatibleNodeError):
        _reads(port)[0]()


def test_the_version_is_the_packages():
    text = (Path(__file__).parents[1] / "pyproject.toml").read_text()
    assert re.search(r'^version\s*= "(.*)"', text, re.M).group(1) == _node.VERSION


@pytest.mark.parametrize("body", [{"status": "ok"}, {"found": "false"}, {"found": None}, {"found": True}])
def test_an_answer_without_the_gateways_word_is_an_error_and_not_no_checkpoint(port, body):
    """A proxy's 200 of its own. ``None`` would start the thread over."""
    import httpx

    def own_page(request: httpx.Request) -> httpx.Response:
        return httpx.Response(200, json=body)

    saver = MyceliumCheckpointSaver("127.0.0.1", port)
    saver._client = httpx.Client(base_url="http://test", transport=httpx.MockTransport(own_page))
    saver._aclient = httpx.AsyncClient(base_url="http://test", transport=httpx.MockTransport(own_page))
    named = {"configurable": {**CONFIG["configurable"], "checkpoint_id": "c"}}
    # Without an id the saver lists the keys first, and that answer has no "keys"; with one it reads the row.
    for config, error in ((CONFIG, pytest.raises(KeyError, match="keys")), (named, pytest.raises(ValueError, match="does not say"))):
        with error:
            saver.get_tuple(config)
        with error:
            asyncio.run(saver.aget_tuple(config))
