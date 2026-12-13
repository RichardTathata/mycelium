"""Providing an MCP tool through the gateway (#974). No node needed: a stub streams the events a node sends on
``POST /gateway/mcp/provide`` and answers ``POST /gateway/mcp/provide/respond`` as it is told.

* ``serve_tool`` opens the stream with a JSON body — the name, the schema, the description and ``stops_on_cancel``, not
  the URL (#974's review) — yields each ``call`` event as a :class:`ToolCall`, skips ``provided``, and a ``cancel`` event
  marks the call it names. The stream's end raises :class:`ToolWithdrawnError` with the node's reason (``withdrawn``),
  or ``stream_ended`` when it ends without one (#974's second review, M4).
* A refused stream raises its typed error: ``409`` :class:`ToolNameHeldError`, ``403``
  :class:`ToolProvideForbiddenError` naming the scope, ``400``, ``413`` and ``429`` :class:`ToolProvideRefusedError`.
* ``respond_tool`` (sync) and ``arespond_tool`` (async) send ``{"call_id", "result"}`` or ``{"call_id", "error"}``;
  ``404 unknown_call`` raises :class:`UnknownToolCallError`, ``403 not_your_stream`` :class:`ToolProvideForbiddenError`.
"""

from __future__ import annotations

import asyncio
import json
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlparse

import pytest

from mycelium import (
    MyceliumAgent,
    ToolCall,
    ToolNameHeldError,
    ToolNameSettlingError,
    ToolProtocolError,
    ToolWithdrawnError,
    ToolProvideForbiddenError,
    ToolProvideRefusedError,
    UnknownToolCallError,
)

CALL = {"call_id": "0" * 31 + "a", "tool": "lookup", "principal": "anonymous", "carried_mandate": None, "arguments": {"q": "moss"}}
CANCEL = {"call_id": CALL["call_id"], "reason": "cancelled", "message": "the call was cancelled"}
PROVIDE = "/gateway/mcp/provide"


class _Node(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"
    seen: list[tuple[str, str, dict]] = []
    open_status = 200
    open_body: dict = {}
    respond_status = 200
    respond_body: dict = {"ok": True}
    last: tuple = ("withdrawn", {"tool": "lookup", "reason": "taken_over", "message": "taken over"})
    broken = False
    bad_call: str | None = None

    def do_POST(self) -> None:  # noqa: N802
        length = int(self.headers.get("Content-Length", 0) or 0)
        body = json.loads(self.rfile.read(length) or b"{}")
        _Node.seen.append(("POST", self.path, body))
        if self.path != PROVIDE:
            self._json(_Node.respond_status, _Node.respond_body)
            return
        try:
            if _Node.open_status != 200:
                self._json(_Node.open_status, _Node.open_body)
                return
            if _Node.broken:
                # A chunked stream cut mid-chunk: the client's transport fails, as on a reset connection.
                self.protocol_version = "HTTP/1.1"
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Transfer-Encoding", "chunked")
                self.end_headers()
                body = "".join(f"event: {e}\ndata: {json.dumps(d)}\n\n" for e, d in
                               (("provided", {"tool": "lookup", "node": "127.0.0.1:7000"}), ("call", CALL))).encode()
                self.wfile.write(f"{len(body):x}\r\n".encode() + body + b"\r\n")
                self.wfile.write(b"ff\r\npartial")
                self.wfile.flush()
                self.close_connection = True
                return
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            events = [("provided", {"tool": "lookup", "node": "127.0.0.1:7000"}), ("call", CALL), ("cancel", CANCEL)]
            if _Node.bad_call is not None:
                self.wfile.write(f"event: call\ndata: {_Node.bad_call}\n\n".encode())
                self.wfile.flush()
                return
            for event, data in events + ([_Node.last] if _Node.last else []):
                self.wfile.write(f"event: {event}\ndata: {json.dumps(data)}\n\n".encode())
                self.wfile.flush()
                time.sleep(0.05)
        except (BrokenPipeError, ConnectionResetError):
            self.close_connection = True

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
    _Node.last = ("withdrawn", {"tool": "lookup", "reason": "taken_over", "message": "taken over"})
    _Node.broken = False
    _Node.bad_call = None
    server = ThreadingHTTPServer(("127.0.0.1", 0), _Node)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield server.server_address[1]
    finally:
        server.shutdown()


async def _all_calls(agent: MyceliumAgent, **kw) -> list[ToolCall]:
    calls: list[ToolCall] = []
    with pytest.raises(ToolWithdrawnError):
        async for c in agent.serve_tool("lookup", **kw):
            calls.append(c)
    return calls


@pytest.mark.parametrize(("last", "reason"), [
    (("withdrawn", {"tool": "lookup", "reason": "taken_over", "message": "taken over"}), "taken_over"),
    (("withdrawn", {"tool": "lookup", "reason": "shutting_down", "message": "shutting down"}), "shutting_down"),
    (None, "stream_ended"),
])
def test_the_streams_end_raises_its_reason(port, last, reason):
    _Node.last = last
    agent = MyceliumAgent("127.0.0.1", port)

    async def run() -> tuple[list[str], str]:
        calls: list[str] = []
        try:
            async for c in agent.serve_tool("lookup"):
                calls.append(c.call_id)
        except ToolWithdrawnError as e:
            return calls, e.reason
        return calls, "no error"

    assert asyncio.run(run()) == ([CALL["call_id"]], reason)


def test_serve_tool_opens_the_stream_with_its_declaration_and_yields_calls(port):
    agent = MyceliumAgent("127.0.0.1", port)
    schema = {"type": "object", "properties": {"q": {"type": "string"}}}
    calls = asyncio.run(_all_calls(agent, schema=schema, description="Look a thing up", stops_on_cancel=True))
    assert [c.call_id for c in calls] == [CALL["call_id"]], "only the call is yielded, not `provided`, `cancel` or `withdrawn`"
    call = calls[0]
    assert (call.tool, call.principal, call.arguments, call.carried_mandate) == ("lookup", "anonymous", {"q": "moss"}, None)
    assert call.cancelled and call.cancel_reason == "cancelled", "the cancel event marks the call it names"
    path, body = next((p, b) for (_, p, b) in _Node.seen if urlparse(p).path == PROVIDE)
    assert urlparse(path).query == "", "nothing in the URL"
    assert body == {"name": "lookup", "schema": schema, "description": "Look a thing up", "stops_on_cancel": True}


def test_an_undeclared_stream_sends_no_stops_on_cancel_and_a_default_schema(port):
    agent = MyceliumAgent("127.0.0.1", port)
    asyncio.run(_all_calls(agent))
    body = next(b for (_, p, b) in _Node.seen if p == PROVIDE)
    assert body == {"name": "lookup", "schema": {"type": "object"}}


@pytest.mark.parametrize(
    ("status", "body", "raised"),
    [
        (409, {"error": "tool_name_held", "detail": "held"}, ToolNameHeldError),
        (409, {"error": "tool_name_settling", "detail": "retry"}, ToolNameSettlingError),
        (400, {"error": "invalid_tool_name", "detail": "bad"}, ToolProvideRefusedError),
        (413, {"error": "request_too_large", "detail": "too big"}, ToolProvideRefusedError),
        (429, {"error": "too_many_provided_tools", "detail": "a cap"}, ToolProvideRefusedError),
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
    asyncio.run(agent.arespond_tool(call, {"found": "async"}))
    posts = [(p, b) for (m, p, b) in _Node.seen if m == "POST"]
    assert posts == [
        ("/gateway/mcp/provide/respond", {"call_id": CALL["call_id"], "result": {"found": True}}),
        ("/gateway/mcp/provide/respond", {"call_id": CALL["call_id"], "error": "nothing found"}),
        ("/gateway/mcp/provide/respond", {"call_id": CALL["call_id"], "result": {"found": "async"}}),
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
    for respond in (lambda: agent.respond_tool(call, "late"), lambda: asyncio.run(agent.arespond_tool(call, "late"))):
        with pytest.raises(raised) as info:
            respond()
        if status == 403:
            assert info.value.error == "not_your_stream"
        else:
            assert info.value.call_id == CALL["call_id"]


def test_a_broken_connection_raises_stream_ended(port):
    """A connection that breaks mid-stream is raised as ``ToolWithdrawnError("stream_ended")``, the transport error its
    cause (#974's third review, minor 7) — not a bare ``httpx`` error."""
    import httpx
    _Node.broken = True
    agent = MyceliumAgent("127.0.0.1", port)

    async def run() -> tuple[list[str], BaseException]:
        calls: list[str] = []
        try:
            async for c in agent.serve_tool("lookup"):
                calls.append(c.call_id)
        except Exception as e:  # noqa: BLE001 - the test inspects what was raised
            return calls, e
        raise AssertionError("no error")

    calls, err = asyncio.run(run())
    assert calls == [CALL["call_id"]]
    assert isinstance(err, ToolWithdrawnError) and err.reason == "stream_ended", repr(err)
    assert isinstance(err.__cause__, httpx.TransportError), repr(err.__cause__)


@pytest.mark.parametrize(("error", "retryable"), [
    ("provide_rate_limited", True), ("tool_name_settling", True), ("too_many_provided_tools", False), ("tool_name_held", False),
])
def test_a_refusal_says_whether_it_is_retryable(port, error, retryable):
    _Node.open_status = 409 if error.startswith("tool_name") else 429
    _Node.open_body = {"error": error, "detail": "d"}
    agent = MyceliumAgent("127.0.0.1", port)
    with pytest.raises(ToolProvideRefusedError) as info:
        asyncio.run(_all_calls(agent))
    assert info.value.retryable is retryable


@pytest.mark.parametrize("data", [
    "not json", "[1]", json.dumps({"call_id": "x"}),
    json.dumps({"call_id": None, "tool": "lookup", "principal": "anonymous"}),
])
def test_a_malformed_event_raises_a_typed_protocol_error(port, data):
    """A ``call`` event this SDK cannot read fails fast as :class:`ToolProtocolError` naming the event (#974's fifth
    review, M3) — not a raw ``JSONDecodeError`` or ``KeyError``, and not skipped."""
    _Node.bad_call = data
    agent = MyceliumAgent("127.0.0.1", port)

    async def run() -> BaseException:
        try:
            async for _ in agent.serve_tool("lookup"):
                pass
        except Exception as e:  # noqa: BLE001 - the test inspects what was raised
            return e
        raise AssertionError("no error")

    err = asyncio.run(run())
    assert isinstance(err, ToolProtocolError) and err.event == "call", repr(err)
