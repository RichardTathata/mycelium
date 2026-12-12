"""Providing an MCP tool through the gateway (#974). No node needed: a stub streams the events a node sends on
``GET /gateway/mcp/provide/{name}`` and answers ``POST /gateway/mcp/provide/respond`` as it is told.

* ``serve_tool`` opens the stream with the schema, the description and ``stops_on_cancel``; it yields each ``call``
  event as a :class:`ToolCall`, skips ``provided``, and a ``cancel`` event marks the call it names.
* A refused stream raises its typed error: ``409`` :class:`ToolNameHeldError`, ``403``
  :class:`ToolProvideForbiddenError` naming the scope, ``400`` :class:`ToolProvideRefusedError`.
* ``respond_tool`` sends ``{"call_id", "result"}`` or ``{"call_id", "error"}``; ``404 unknown_call`` raises
  :class:`UnknownToolCallError`, ``403 not_your_stream`` :class:`ToolProvideForbiddenError`.
"""

from __future__ import annotations

import asyncio
import json
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

import pytest

from mycelium import (
    MyceliumAgent,
    ToolCall,
    ToolNameHeldError,
    ToolProvideForbiddenError,
    ToolProvideRefusedError,
    UnknownToolCallError,
)

CALL = {"call_id": "0" * 31 + "a", "tool": "lookup", "principal": "anonymous", "carried_mandate": None, "arguments": {"q": "moss"}}
CANCEL = {"call_id": CALL["call_id"], "reason": "authority_lapsed", "message": "the call's authority lapsed"}


class _Node(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"
    seen: list[tuple[str, str, dict]] = []
    open_status = 200
    open_body: dict = {}
    respond_status = 200
    respond_body: dict = {"ok": True}

    def do_GET(self) -> None:  # noqa: N802
        _Node.seen.append(("GET", self.path, {}))
        try:
            if _Node.open_status != 200:
                self._json(_Node.open_status, _Node.open_body)
                return
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for event, data in (("provided", {"tool": "lookup", "node": "127.0.0.1:7000"}), ("call", CALL), ("cancel", CANCEL)):
                self.wfile.write(f"event: {event}\ndata: {json.dumps(data)}\n\n".encode())
                self.wfile.flush()
                time.sleep(0.05)
        except (BrokenPipeError, ConnectionResetError):
            self.close_connection = True

    def do_POST(self) -> None:  # noqa: N802
        length = int(self.headers.get("Content-Length", 0) or 0)
        _Node.seen.append(("POST", self.path, json.loads(self.rfile.read(length) or b"{}")))
        self._json(_Node.respond_status, _Node.respond_body)

    def _json(self, status: int, body: dict) -> None:
        raw = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        try:
            self.end_headers()
            self.wfile.write(raw)
        except (BrokenPipeError, ConnectionResetError):
            self.close_connection = True

    def log_message(self, *_: object) -> None:
        pass


@pytest.fixture
def port():
    _Node.seen, _Node.open_status, _Node.open_body = [], 200, {}
    _Node.respond_status, _Node.respond_body = 200, {"ok": True}
    server = ThreadingHTTPServer(("127.0.0.1", 0), _Node)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield server.server_address[1]
    finally:
        server.shutdown()


async def _all_calls(agent: MyceliumAgent, **kw) -> list[ToolCall]:
    return [c async for c in agent.serve_tool("lookup", **kw)]


def test_serve_tool_opens_the_stream_with_its_declaration_and_yields_calls(port):
    agent = MyceliumAgent("127.0.0.1", port)
    schema = {"type": "object", "properties": {"q": {"type": "string"}}}
    calls = asyncio.run(_all_calls(agent, schema=schema, description="Look a thing up", stops_on_cancel=True))
    assert [c.call_id for c in calls] == [CALL["call_id"]], "only the call is yielded, not `provided` or `cancel`"
    call = calls[0]
    assert (call.tool, call.principal, call.arguments, call.carried_mandate) == ("lookup", "anonymous", {"q": "moss"}, None)
    assert call.cancelled and call.cancel_reason == "authority_lapsed", "the cancel event marks the call it names"
    path = next(p for (m, p, _) in _Node.seen if m == "GET")
    url = urlparse(path)
    assert url.path == "/gateway/mcp/provide/lookup"
    q = parse_qs(url.query)
    assert json.loads(q["schema"][0]) == schema
    assert q["description"] == ["Look a thing up"]
    assert q["stops_on_cancel"] == ["true"]


def test_an_undeclared_stream_sends_no_stops_on_cancel_and_a_default_schema(port):
    agent = MyceliumAgent("127.0.0.1", port)
    asyncio.run(_all_calls(agent))
    q = parse_qs(urlparse(next(p for (m, p, _) in _Node.seen if m == "GET")).query)
    assert "stops_on_cancel" not in q
    assert json.loads(q["schema"][0]) == {"type": "object"}


@pytest.mark.parametrize(
    ("status", "body", "raised"),
    [
        (409, {"error": "tool_name_held", "detail": "held"}, ToolNameHeldError),
        (400, {"error": "invalid_tool_name", "detail": "bad"}, ToolProvideRefusedError),
        (403, {"error": "insufficient scope", "required_scope": "mcp:provide"}, ToolProvideForbiddenError),
    ],
)
def test_a_refused_stream_raises_its_typed_error(port, status, body, raised):
    _Node.open_status, _Node.open_body = status, body
    agent = MyceliumAgent("127.0.0.1", port)
    with pytest.raises(raised) as info:
        asyncio.run(_all_calls(agent))
    if status == 403:
        assert info.value.required_scope == "mcp:provide"
    else:
        assert (info.value.status, info.value.error) == (status, body["error"])


def test_respond_tool_sends_the_result_or_the_error(port):
    agent = MyceliumAgent("127.0.0.1", port)
    call = ToolCall(call_id=CALL["call_id"], tool="lookup", principal="anonymous", carried_mandate=None, arguments={})
    agent.respond_tool(call, {"found": True})
    agent.respond_tool(call, error="nothing found")
    posts = [(p, b) for (m, p, b) in _Node.seen if m == "POST"]
    assert posts == [
        ("/gateway/mcp/provide/respond", {"call_id": CALL["call_id"], "result": {"found": True}}),
        ("/gateway/mcp/provide/respond", {"call_id": CALL["call_id"], "error": "nothing found"}),
    ]


@pytest.mark.parametrize(
    ("status", "body", "raised"),
    [
        (404, {"error": "unknown_call", "detail": "gone"}, UnknownToolCallError),
        (403, {"error": "not_your_stream", "detail": "another principal's"}, ToolProvideForbiddenError),
    ],
)
def test_a_refused_answer_raises_its_typed_error(port, status, body, raised):
    _Node.respond_status, _Node.respond_body = status, body
    agent = MyceliumAgent("127.0.0.1", port)
    call = ToolCall(call_id=CALL["call_id"], tool="lookup", principal="anonymous", carried_mandate=None, arguments={})
    with pytest.raises(raised) as info:
        agent.respond_tool(call, "late")
    if status == 403:
        assert info.value.error == "not_your_stream"
    else:
        assert info.value.call_id == CALL["call_id"]
