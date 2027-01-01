"""An SDK and a node of another generation: refused before the first call, naming both; silence is no mismatch."""

import asyncio
import json
import socket
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import httpx
import pytest

import mycelium
from mycelium import A2aClient, IncompatibleNodeError, MyceliumAgent, TupleSpace
from mycelium import _pool, _version

NODE = {"status": "ok", "node_id": "127.0.0.1:7946"}


class _Node(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    health: object = None
    guarantees: tuple = (403, {"error": "insufficient scope"})
    seen: list = []
    agents: set = set()

    def _answer(self, status: int, body: object) -> None:
        data = body if isinstance(body, bytes) else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def _any(self) -> None:
        self.rfile.read(int(self.headers.get("Content-Length", 0)))
        _Node.seen.append(self.path.split("?")[0])
        _Node.agents.add(self.headers.get("User-Agent"))
        if self.path == "/health":
            if _Node.health == "reset":
                self.close_connection = True
                return self.connection.shutdown(socket.SHUT_RDWR)
            if _Node.health == "slow":
                time.sleep(0.6)
            status, body = _Node.health if isinstance(_Node.health, tuple) else (200, _Node.health)
            return self._answer(status, body)
        if self.path == "/gateway/guarantees":
            return self._answer(*_Node.guarantees)
        self._answer(200, {"ok": True, "keys": ["k"], "id": "1.1", "result": {"id": "t", "status": {"state": "completed"}}})

    do_GET = do_POST = _any  # noqa: N815

    def log_message(self, *_: object) -> None:
        pass


@pytest.fixture
def node(monkeypatch, api_look):
    monkeypatch.delenv("MYCELIUM_GATEWAY_TOKEN", raising=False)
    _Node.health, _Node.guarantees, _Node.seen, _Node.agents = {**NODE, "api": 3}, (403, {}), [], set()
    server = ThreadingHTTPServer(("127.0.0.1", 0), _Node)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    yield server.server_address[1]
    server.shutdown()
    server.server_close()


def test_a_node_of_this_api_is_asked_once(node):
    agent = MyceliumAgent("127.0.0.1", node)
    assert agent.keys() == ["k"] and agent.keys() == ["k"]
    assert _Node.seen == ["/health", "/gateway/kv/keys", "/gateway/kv/keys"]
    assert _Node.agents == {f"mycelium-py/{mycelium.VERSION}"}


@pytest.mark.parametrize(
    "health, guarantees, named",
    [
        (NODE, (200, {"version": "2.46.0"}), "2.46.0"),
        (NODE, (403, {"error": "insufficient scope"}), None),
        ({**NODE, "api": 4}, (200, {"version": "4.0.0"}), "API 4"),
        ({**NODE, "api": 2}, (200, {"version": "3.0.0"}), "API 2"),
    ],
)
def test_another_generation_is_refused_and_nothing_is_sent(node, health, guarantees, named):
    _Node.health, _Node.guarantees = health, guarantees
    agent = MyceliumAgent("127.0.0.1", node)

    async def stream() -> None:
        async for _ in agent.on_signal("k"):
            pass

    calls = [
        agent.keys,
        lambda: agent.set("k", b"v"),
        lambda: asyncio.run(TupleSpace("127.0.0.1", node, "ns").put("s", b"x")),
        lambda: A2aClient(f"http://127.0.0.1:{node}").send("a/b", "hi"),
        lambda: list(A2aClient(f"http://127.0.0.1:{node}").stream("a/b", "hi")),
        lambda: asyncio.run(stream()),
    ]
    for call in calls:
        with pytest.raises(IncompatibleNodeError) as e:
            call()
        assert e.value.node_version == named and e.value.sdk_version == mycelium.VERSION
        assert mycelium.VERSION in str(e.value) and (named or "older than 3.0") in str(e.value)
    assert set(_Node.seen) <= {"/health", "/gateway/guarantees"}, "nothing else was sent"
    assert agent.health()["node_id"] == NODE["node_id"], "what the node is can still be read"
    _Node.health = {**NODE, "api": 3}
    assert agent.keys() == ["k"], "the node was upgraded: the same handle works"


def test_a_node_that_names_its_version_alone_is_taken(node):
    _Node.health, _Node.guarantees = NODE, (200, {"version": "3.0.0"})
    assert MyceliumAgent("127.0.0.1", node).keys() == ["k"]


@pytest.mark.parametrize("health", [(404, {"error": "not found"}), (502, b"<html>"), (200, b"<html>login"), (200, {"status": "ok"}), (200, [1]), "slow"])
def test_a_health_that_cannot_be_read_is_no_mismatch(node, health, monkeypatch):
    monkeypatch.setattr(_pool, "LOOK_SECS", 0.2)
    _Node.health = health
    agent = MyceliumAgent("127.0.0.1", node)
    assert agent.keys() == ["k"] and agent.keys() == ["k"]
    assert _Node.seen.count("/health") == 1, "asked once"


def test_one_look_serves_every_handle_on_an_address(node):
    for _ in range(3):
        assert MyceliumAgent("127.0.0.1", node).keys() == ["k"]
    assert A2aClient(f"http://127.0.0.1:{node}/").send("a/b", "hi") == ""
    assert _Node.seen.count("/health") == 1, _Node.seen


def test_a_health_that_is_cut_off_is_asked_again_and_not_at_every_call(node, monkeypatch):
    _Node.health = "reset"
    agent = MyceliumAgent("127.0.0.1", node)
    assert [agent.keys() for _ in range(3)] == [["k"]] * 3, "no mismatch"
    assert _Node.seen.count("/health") == 1, "not again at once"
    monkeypatch.setattr(_version, "AGAIN_SECS", 0.0)
    _pool.LOOKS.lost(f"http://127.0.0.1:{node}")
    _Node.health = {**NODE, "api": 4}
    with pytest.raises(IncompatibleNodeError):
        agent.keys()


@pytest.mark.parametrize("asynchronous", [False, True])
def test_a_node_replaced_behind_an_address_is_asked_after_a_failed_connection(monkeypatch, api_look, asynchronous):
    monkeypatch.setattr(_version, "AGAIN_SECS", 0.0)
    _Node.health, _Node.seen = {**NODE, "api": 3}, []
    server = ThreadingHTTPServer(("127.0.0.1", 0), _Node)
    port = server.server_address[1]

    def up(s: ThreadingHTTPServer) -> None:
        s.daemon_threads = True
        threading.Thread(target=s.serve_forever, daemon=True).start()

    def call() -> object:
        if asynchronous:
            return asyncio.run(TupleSpace("127.0.0.1", port, "ns").put("s", b"x"))
        with MyceliumAgent("127.0.0.1", port) as agent:
            return agent.keys()

    up(server)
    call()
    server.shutdown()
    server.server_close()
    with pytest.raises(httpx.ConnectError):
        call()
    _Node.health = {**NODE, "api": 4}
    server = ThreadingHTTPServer(("127.0.0.1", port), _Node)
    up(server)
    try:
        with pytest.raises(IncompatibleNodeError):
            call()
    finally:
        server.shutdown()
        server.server_close()


def test_a_node_that_is_not_there_gives_the_calls_own_error(api_look, monkeypatch):
    server = ThreadingHTTPServer(("127.0.0.1", 0), _Node)
    port = server.server_address[1]
    server.server_close()
    agent = MyceliumAgent("127.0.0.1", port)
    with pytest.raises(httpx.ConnectError):
        agent.keys()
    assert not _pool.LOOKS.due(f"http://127.0.0.1:{port}"), "not at once"
    monkeypatch.setattr(_version, "AGAIN_SECS", 0.0)
    with pytest.raises(httpx.ConnectError):
        agent.keys()
    assert _pool.LOOKS.due(f"http://127.0.0.1:{port}"), "asked again once it is there"


def test_the_version_is_the_packages():
    text = (Path(__file__).parents[1] / "pyproject.toml").read_text()
    assert f'version     = "{mycelium.VERSION}"' in text
    assert mycelium.VERSION.split(".")[0] == "1" and mycelium.API == 3
